#!/bin/sh
# Le `gh` des essais : il répond d'après le dépôt distant local, avec les erreurs du vrai.
here=$(cd "$(dirname "$0")" && pwd)
remote="$here/remote.git"
echo "$*" >> "$here/gh.log"
missing() { echo "gh: Not Found (HTTP 404)" >&2; exit 1; }
tip() { git --git-dir="$remote" rev-parse --verify -q "refs/heads/$1" || missing; }
repo='{"name":"app","owner":{"login":"acme"}}'
pr() {
  state=open; merged=null; draft=false
  [ -f "$here/fusionnee" ] && { state=closed; merged='"2026-12-25T10:00:00Z"'; }
  [ -f "$here/brouillon" ] && draft=true
  sha=$(tip "$(cat "$here/pr")")
  # GitHub montre l'ancienne tête pendant quelques lectures après un push.
  late=$(cat "$here/retard" 2>/dev/null || echo 0)
  [ "$late" -gt 0 ] && { sha=$(cat "$here/ancienne"); echo $((late - 1)) > "$here/retard"; }
  printf '{"number":7,"node_id":"PR_essai7","title":"PR","html_url":"https://github.com/acme/app/pull/7","state":"%s","draft":%s,"merged_at":%s,"base":{"ref":"main","sha":"%s","repo":%s},"head":{"ref":"%s","sha":"%s","repo":%s}}' \
    "$state" "$draft" "$merged" "$(tip main)" "$repo" "$(cat "$here/pr")" "$sha" "$repo"
}
[ -f "$here/deconnecte" ] && { echo "To get started with GitHub CLI, please run:  gh auth login" >&2; exit 4; }
case " $* " in *" --allow-escape-sequences "*) escapes=1 ;; *) escapes= ;; esac
[ -n "$escapes" ] && [ -f "$here/ancien" ] && { echo "unknown flag: --allow-escape-sequences" >&2; exit 1; }
if [ "$2" = graphql ]; then
  case "$*" in *markPullRequestReadyForReview*id=PR_essai7*) ;; *) echo "gh: refusé" >&2; exit 1 ;; esac
  [ -f "$here/interdit" ] && { echo "gh: essai does not have the correct permissions to execute \`MarkPullRequestReadyForReview\`" >&2; exit 1; }
  rm -f "$here/brouillon"
  [ -f "$here/coupure" ] && { echo "error connecting to api.github.com" >&2; exit 1; }
  echo '{"data":{"markPullRequestReadyForReview":{"pullRequest":{"isDraft":false}}}}'; exit 0
fi
if [ "$3" = POST ]; then
  cat > "$here/post.json"
  if grep -q '"draft":true' "$here/post.json"; then
    [ -f "$here/sans-brouillon" ] && { echo "gh: Draft pull requests are not supported in this repository. (HTTP 422)" >&2; exit 1; }
    : > "$here/brouillon"
  fi
  sed -n 's/.*"head":"\([^"]*\)".*/\1/p' "$here/post.json" > "$here/pr"
  [ -f "$here/coupure" ] && { echo "error connecting to api.github.com" >&2; exit 1; }
  pr; exit 0
fi
for endpoint in "$@"; do :; done
case "$endpoint" in
  user) echo '{"login":"essai"}' ;;
  repos/acme/app) cat "$here/repo.json" ;;
  repos/acme/app/actions/jobs/*/logs)
    # Mot pour mot ce que répond gh 2.106.
    [ -z "$escapes" ] && [ ! -f "$here/ancien" ] && {
      echo "the response contains terminal escape sequences; pass --allow-escape-sequences to output it anyway" >&2; exit 1; }
    printf 'HTTP/2.0 200 OK\r\nContent-Type: text/plain\r\n\r\n'
    cat "$here/journal" ;;
  repos/acme/app/commits/*/check-runs\?*)
    # `ci` contient la conclusion du seul contrôle ; sans lui, GitHub n'en a encore aucun.
    sha=${endpoint#repos/acme/app/commits/}; sha=${sha%%/*}
    [ -f "$here/ci" ] || { echo '{"total_count":0,"check_runs":[]}'; exit 0; }
    printf '{"total_count":1,"check_runs":[{"id":5,"name":"test","head_sha":"%s","status":"completed","conclusion":"%s","html_url":"https://github.com/acme/app/actions/runs/1/job/5","app":{"id":15368,"slug":"github-actions"}}]}' "$sha" "$(cat "$here/ci")" ;;
  repos/acme/app/commits/*/status\?*)
    sha=${endpoint#repos/acme/app/commits/}
    printf '{"sha":"%s","total_count":0,"statuses":[]}' "${sha%%/*}" ;;
  repos/acme/app/rules/branches/*) echo '[]' ;;
  repos/acme/app/branches/*)
    name=${endpoint#repos/acme/app/branches/}
    sha=$(tip "$name") || missing
    printf '{"name":"%s","commit":{"sha":"%s"}}' "$name" "$sha" ;;
  repos/acme/app/compare/main...*)
    sha=${endpoint##*...}
    base=$(git --git-dir="$remote" merge-base main "$sha") || missing
    ahead=$(git --git-dir="$remote" rev-list --count "main..$sha")
    status=diverged; [ "$base" = "$(tip main)" ] && status=ahead
    printf '{"status":"%s","ahead_by":%s,"merge_base_commit":{"sha":"%s"}}' "$status" "$ahead" "$base" ;;
  repos/acme/app/pulls/7) [ -f "$here/pr" ] && pr || missing ;;
  repos/acme/app/pulls\?*)
    wanted=$(printf '%s' "$endpoint" | sed -e 's/.*head=acme%3A//' -e 's/&.*//' -e 's/%2F/\//g')
    if [ -f "$here/pr" ] && [ "$wanted" = "$(cat "$here/pr")" ]; then printf '['; pr; printf ']'; else echo '[]'; fi ;;
  *) missing ;;
esac
