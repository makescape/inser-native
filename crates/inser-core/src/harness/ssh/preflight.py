# Exécuté en mémoire sur la cible par Python en mode isolé. Le premier message
# ne contient ni clé de session ni consigne. Attendre la confirmation du client
# avant tout « attach », qui peut créer un profil ou démarrer un démon.
import hashlib
import json
import os
import platform
import pwd
import re
import socket
import stat
import subprocess
import sys


def require(condition):
    if not condition:
        raise ValueError()


def report(message):
    print(json.dumps(message, separators=(",", ":")), flush=True)


def directory(path):
    require(os.path.isabs(path) and os.path.realpath(path) == path)
    info = os.lstat(path)
    require(stat.S_ISDIR(info.st_mode))
    return (info.st_dev, info.st_ino)


def private(path):
    if not os.path.lexists(path):
        return None
    identity = directory(path)
    info = os.lstat(path)
    require(info.st_uid == uid and info.st_mode & 0o077 == 0)
    require(os.access(path, os.R_OK | os.X_OK | os.W_OK))
    return identity


def beneath(parent, path):
    return os.path.commonpath([parent, path]) == parent


def check_profile():
    private(root)
    identity = private(data)
    folder = data
    while folder != "/":
        require(not os.path.lexists(os.path.join(folder, ".git")))
        folder = os.path.dirname(folder)
    return identity


def trusted(path, executable):
    require(os.path.realpath(path) == path)
    info = os.lstat(path)
    require(stat.S_ISREG(info.st_mode) and info.st_uid in (uid, 0))
    require(info.st_mode & 0o022 == 0 and info.st_size <= 1024 ** 3)
    require(bool(info.st_mode & 0o111) == executable)
    if executable:
        require(os.access(path, os.X_OK))


def binary_flag(option):
    return subprocess.check_output(
        [program, option], stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        text=True, timeout=5,
    ).strip()


reason = "system"
try:
    args = json.loads(sys.stdin.buffer.readline(32768))
    require(platform.system() == "Linux")
    require(platform.machine() in ("x86_64", "aarch64"))
    require(tuple(map(int, os.confstr("CS_GNU_LIBC_VERSION").split()[1].split("."))) >= (2, 35))
    uid = os.getuid()
    account = pwd.getpwuid(uid)
    home = os.environ["HOME"]
    require(uid != 0 and os.geteuid() == uid and home == account.pw_dir)
    home_id = directory(home)
    require(os.stat(home).st_uid == uid and os.stat(home).st_mode & 0o022 == 0)
    peer = os.environ["SSH_CONNECTION"].split()
    require(len(peer) == 4)
    name = socket.gethostname()
    require(name and account.pw_name)

    reason = "project"
    root = os.path.join(home, ".orcharness")
    project = args["project"]
    project_id = directory(project)
    require(os.access(project, os.R_OK | os.X_OK | os.W_OK))
    package = args["package"]
    for path in (package, root):
        require(not beneath(path, project) and not beneath(project, path))

    reason = "profile"
    kernel = args["kind"] == "kernel"
    data = os.path.join(root, "data" if kernel else "bash")
    require(not beneath(data, package) and not beneath(package, data))
    data_id = check_profile()

    reason = "package"
    directory(package)
    directory(os.path.join(package, "bin"))
    for folder in (package, os.path.join(package, "bin")):
        info = os.stat(folder)
        require(info.st_uid in (uid, 0) and info.st_mode & 0o022 == 0)
    manifest = os.path.join(package, "harness.json")
    trusted(manifest, False)
    with open(manifest, "rb") as source:
        raw = source.read(131073)
    require(len(raw) <= 131072 and hashlib.sha256(raw).hexdigest() == args["sha256"])
    config = json.loads(raw)
    require(config["format"] == 1 and config["id"] == "orcharness-server")
    require(config["target"] == platform.machine() + "-unknown-linux-gnu")
    build = config["version"]
    require(re.fullmatch(r"[a-zA-Z0-9._+-]{1,160}", build))
    require(config["launch"] == {"protocol": 1, "program": "bin/orcharness-kernel-server", "args": ["attach"]})
    files = config["files"]
    require(4 <= len(files) <= 256)
    for exe in ("orcharness-kernel-server", "orcharness-bash", "orcharness-kernel-claude-sdk"):
        require(files["bin/" + exe]["executable"] is True)
    require(files["bin/bridge.json"]["executable"] is False)
    for path, spec in files.items():
        require(path and not os.path.isabs(path) and all(p not in ("", ".", "..") for p in path.split("/")))
        absolute = os.path.join(package, path)
        trusted(absolute, spec["executable"])
        checksum = hashlib.sha256()
        with open(absolute, "rb") as source:
            for chunk in iter(lambda: source.read(262144), b""):
                checksum.update(chunk)
        require(checksum.hexdigest() == spec["sha256"])

    reason = "version"
    require(config["rpcProtocol"] == args["rpc"])
    binary = "orcharness-kernel-server" if kernel else "orcharness-bash"
    program = os.path.join(package, "bin", binary)
    require(binary_flag("--rpc-protocol") == str(args["rpc"]))
    version = binary_flag("--version")
    require(version == binary + " " + (build if kernel else build.split("+")[0]))
    reason = "profile"
    require(check_profile() == data_id)
    reason = "project"
    require(directory(project) == project_id)
    report({"user": account.pw_name, "name": name, "build": build, "version": version,
            "data": data, "profile": data_id, "project": project,
            "identity": [peer[2:], uid, home_id, project_id]})
    reason = "project"
    # La première requête RPC peut suivre immédiatement. Pas de lecture
    # anticipée qui en perdrait le début lors du remplacement du processus.
    for expected in b"attach\n":
        require(os.read(0, 1) == bytes([expected]))
    require(directory(project) == project_id)
    reason = "profile"
    require(check_profile() == data_id)
    reason = "attach"
    os.umask(0o077)
    # Seulement un nouveau service. Le réglage du serveur prime sur celui de la fenêtre.
    if os.environ.get("ORCHARNESS_MASK_HOST") != "0":
        os.environ["ORCHARNESS_MASK_HOST"] = "1"
    if kernel:
        # Pas de préparation automatique de paquets sur un nouvel hôte.
        flags = os.environ.get("ORCHARNESS_KERNEL_FLAGS", "")
        os.environ["ORCHARNESS_KERNEL_FLAGS"] = (flags + "," if flags else "") + "kernel.python_env=off"
    os.execv(program, [program, "attach"] + ([] if kernel else ["--data", data]))
except Exception:
    report({"refused": reason})
    sys.exit(1)
