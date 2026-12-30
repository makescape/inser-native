// L'écoute d'Apple (macOS 26), appelée par le programme d'écoute. Rien ne sort du Mac ; la première
// fois, une langue se télécharge chez Apple. L'emploi de SpeechAnalyzer suit celui de T3 Code
// (MIT), tiré lui-même de @react-native-ai/apple (MIT, Callstack).
import AVFoundation
import Foundation
import Speech

/// `kind` : 0 le résultat, 1 langue inconnue, 2 indisponible sur ce Mac, 3 échec, 4 la langue se télécharge.
public typealias Answer = @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<CChar>) -> Void

private struct Asker: @unchecked Sendable {
    let context: UnsafeMutableRawPointer?
    let answer: Answer
    func say(_ kind: Int32, _ text: String) { text.withCString { answer(context, kind, $0) } }
}

private final class Work: @unchecked Sendable {
    let task: Task<Void, Never>
    init(_ task: Task<Void, Never>) { self.task = task }
}

private enum Refused: Error { case language, unavailable, sound }

@available(macOS 26, *)
private func transcriber(_ locale: Locale) -> SpeechTranscriber {
    SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [], attributeOptions: [])
}

/// Le son, tel que l'écoute d'Apple le demande.
@available(macOS 26, *)
private func input(_ samples: [Float], for module: SpeechTranscriber) async throws -> AnalyzerInput {
    guard let ours = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false),
          let whole = AVAudioPCMBuffer(pcmFormat: ours, frameCapacity: AVAudioFrameCount(samples.count)),
          let wanted = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [module]) else { throw Refused.sound }
    whole.frameLength = whole.frameCapacity
    samples.withUnsafeBufferPointer { whole.floatChannelData![0].update(from: $0.baseAddress!, count: samples.count) }
    if wanted == ours { return AnalyzerInput(buffer: whole) }
    let room = AVAudioFrameCount(Double(samples.count) * wanted.sampleRate / 16_000) + 4096
    guard let converter = AVAudioConverter(from: ours, to: wanted), let out = AVAudioPCMBuffer(pcmFormat: wanted, frameCapacity: room) else { throw Refused.sound }
    var given = false
    var failure: NSError?
    converter.convert(to: out, error: &failure) { _, status in
        status.pointee = given ? .endOfStream : .haveData
        defer { given = true }
        return given ? nil : whole
    }
    if let failure { throw failure }
    return AnalyzerInput(buffer: out)
}

@available(macOS 26, *)
private func listen(_ samples: [Float], _ language: String, _ asker: Asker) async throws -> String {
    guard SpeechTranscriber.isAvailable else { throw Refused.unavailable }
    guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: language)) else { throw Refused.language }
    let module = transcriber(locale)
    switch await AssetInventory.status(forModules: [module]) {
    case .installed: break
    case .unsupported: throw Refused.language
    default:
        // Une langue déjà sur ce Mac passe aussi par ici : elle n'est que réservée, sans attente.
        let name = locale.identifier(.bcp47)
        if await !SpeechTranscriber.installedLocales.contains(where: { $0.identifier(.bcp47) == name }) { asker.say(4, name) }
        if let request = try await AssetInventory.assetInstallationRequest(supporting: [module]) { try await request.downloadAndInstall() }
    }
    let sound = try await input(samples, for: module)
    let analyzer = SpeechAnalyzer(modules: [module])
    let collected = Task { () throws -> String in
        var heard: [String] = []
        for try await result in module.results where result.isFinal {
            let text = String(result.text.characters).trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { heard.append(text) }
        }
        return heard.joined(separator: " ")
    }
    do {
        let (stream, feed) = AsyncStream<AnalyzerInput>.makeStream()
        feed.yield(sound)
        feed.finish()
        if let last = try await analyzer.analyzeSequence(stream) { try await analyzer.finalizeAndFinish(through: last) } else { await analyzer.cancelAndFinishNow() }
        return try await collected.value
    } catch {
        collected.cancel()
        await analyzer.cancelAndFinishNow()
        throw error
    }
}

/// Les langues que ce Mac sait écouter, séparées par des virgules. Vide : aucune, ou macOS trop ancien.
@_cdecl("inser_apple_languages")
public func languages(_ context: UnsafeMutableRawPointer?, _ answer: @escaping Answer) {
    let asker = Asker(context: context, answer: answer)
    guard #available(macOS 26, *) else { return asker.say(2, "") }
    Task.detached {
        guard SpeechTranscriber.isAvailable else { return asker.say(2, "") }
        asker.say(0, await SpeechTranscriber.supportedLocales.map { $0.identifier(.bcp47) }.sorted().joined(separator: ","))
    }
}

/// Transcrit `count` échantillons à 16 kHz. Rend de quoi abandonner, à libérer par `inser_apple_release`.
@_cdecl("inser_apple_transcribe")
public func transcribe(_ samples: UnsafePointer<Float>, _ count: Int, _ language: UnsafePointer<CChar>, _ context: UnsafeMutableRawPointer?, _ answer: @escaping Answer) -> UnsafeMutableRawPointer {
    let asker = Asker(context: context, answer: answer)
    let (sound, wanted) = (Array(UnsafeBufferPointer(start: samples, count: count)), String(cString: language))
    let task = Task.detached {
        guard #available(macOS 26, *) else { return asker.say(2, "") }
        do { asker.say(0, try await listen(sound, wanted, asker)) }
        catch Refused.language { asker.say(1, wanted) }
        catch Refused.unavailable { asker.say(2, "") }
        catch { asker.say(3, error.localizedDescription) }
    }
    return Unmanaged.passRetained(Work(task)).toOpaque()
}

/// `stop` : abandonne ce qui n'est pas fini. La réponse arrive quand même, une fois.
@_cdecl("inser_apple_release")
public func release(_ work: UnsafeMutableRawPointer, _ stop: Bool) {
    let work = Unmanaged<Work>.fromOpaque(work).takeRetainedValue()
    if stop { work.task.cancel() }
}
