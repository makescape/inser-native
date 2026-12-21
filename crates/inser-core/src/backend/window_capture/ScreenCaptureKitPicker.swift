// Pont C du sélecteur de fenêtre de macOS (US25), pour `window_capture::native`.
//
// Sélecteur : SCContentSharingPicker limité à `.singleWindow` ; Inser n'énumère jamais les
// fenêtres (pas de SCShareableContent). Capture : SCScreenshotManager sur le filtre reçu à la
// sélection, fenêtre seule, sans curseur ni ombre. Rien n'est écrit sur le disque.
//
// Requiert macOS 14. Compilé et lié par l'application (build.rs, hors de ce module) ; à
// enregistrer côté Rust par `NativeBridge { pick: inser_wc_pick, capture: inser_wc_capture,
// release: inser_wc_release }`. Chaque appel rappelle `done` une seule fois.

import CoreGraphics
import Foundation
import ScreenCaptureKit

private let statusOk: Int32 = 0
private let statusCancelled: Int32 = 1
private let statusDenied: Int32 = 2
private let statusGone: Int32 = 3
private let statusNotAWindow: Int32 = 4
private let statusUnavailable: Int32 = 5
private let statusBusy: Int32 = 6

public typealias PickDone = @convention(c) (UnsafeMutableRawPointer?, Int32, UInt64, Double) -> Void
public typealias CaptureDone = @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<UInt8>?, Int, UInt32, UInt32, Double) -> Void

/// `UnsafeMutableRawPointer` opaque transmis tel quel au rappel.
private struct Context: @unchecked Sendable {
    let raw: UnsafeMutableRawPointer?
}

@available(macOS 14.0, *)
private final class WindowPicker: NSObject, SCContentSharingPickerObserver, @unchecked Sendable {
    static let shared = WindowPicker()

    private let lock = NSLock()
    private var filters: [UInt64: SCContentFilter] = [:]
    private var next: UInt64 = 1
    private var pending: (Context, PickDone)?

    func pick(_ ctx: Context, _ done: @escaping PickDone) {
        lock.lock()
        if pending != nil {
            lock.unlock()
            done(ctx.raw, statusBusy, 0, 0)
            return
        }
        pending = (ctx, done)
        lock.unlock()
        DispatchQueue.main.async {
            let picker = SCContentSharingPicker.shared
            var configuration = SCContentSharingPickerConfiguration()
            configuration.allowedPickerModes = [.singleWindow]
            configuration.allowsChangingSelectedContent = false
            picker.defaultConfiguration = configuration
            picker.add(self)
            picker.isActive = true
            picker.present(using: .window)
        }
    }

    private func finish(_ status: Int32, _ filter: SCContentFilter?) {
        lock.lock()
        guard let waiting = pending else {
            lock.unlock()
            return
        }
        let (ctx, done) = waiting
        pending = nil
        var token: UInt64 = 0
        var scale = 0.0
        if status == statusOk, let filter {
            token = next
            next += 1
            filters[token] = filter
            scale = Double(filter.pointPixelScale)
        }
        lock.unlock()
        DispatchQueue.main.async {
            let picker = SCContentSharingPicker.shared
            picker.remove(self)
            picker.isActive = false
        }
        done(ctx.raw, status, token, scale)
    }

    func contentSharingPicker(_ picker: SCContentSharingPicker, didCancelFor stream: SCStream?) {
        finish(statusCancelled, nil)
    }

    func contentSharingPicker(_ picker: SCContentSharingPicker, didUpdateWith filter: SCContentFilter, for stream: SCStream?) {
        // Fenêtre seule : un écran ou une application ne sont jamais acceptés.
        finish(filter.style == .window ? statusOk : statusNotAWindow, filter.style == .window ? filter : nil)
    }

    func contentSharingPickerStartDidFailWithError(_ error: Error) {
        finish(Self.status(of: error), nil)
    }

    func release(_ token: UInt64) {
        lock.lock()
        filters[token] = nil
        lock.unlock()
    }

    // Mêmes limites que CapturedFrame en Rust, avant toute allocation.
    private static func validSize(_ width: CGFloat, _ height: CGFloat) -> Bool {
        (1...8192).contains(width) && (1...8192).contains(height) && width * height <= 4096 * 4096
    }

    func capture(_ token: UInt64, _ ctx: Context, _ done: @escaping CaptureDone) {
        lock.lock()
        let filter = filters[token]
        lock.unlock()
        guard let filter, filter.style == .window else {
            done(ctx.raw, statusGone, nil, 0, 0, 0, 0)
            return
        }
        let scale = CGFloat(filter.pointPixelScale)
        let width = (filter.contentRect.width * scale).rounded()
        let height = (filter.contentRect.height * scale).rounded()
        guard (1...4).contains(scale), Self.validSize(width, height) else {
            done(ctx.raw, statusGone, nil, 0, 0, 0, 0)
            return
        }
        let configuration = SCStreamConfiguration()
        configuration.width = Int(width)
        configuration.height = Int(height)
        configuration.showsCursor = false
        configuration.ignoreShadowsSingleWindow = true
        configuration.capturesAudio = false
        SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration) { image, error in
            guard let image, error == nil else {
                done(ctx.raw, error.map(Self.status(of:)) ?? statusGone, nil, 0, 0, 0, 0)
                return
            }
            Self.deliver(image, scale: Double(scale), ctx, done)
        }
    }

    /// RGBA 8 bits, lignes contiguës ; le tampon est effacé après le rappel.
    private static func deliver(_ image: CGImage, scale: Double, _ ctx: Context, _ done: CaptureDone) {
        let (width, height) = (image.width, image.height)
        guard validSize(CGFloat(width), CGFloat(height)), let space = CGColorSpace(name: CGColorSpace.sRGB) else {
            done(ctx.raw, statusGone, nil, 0, 0, 0, 0)
            return
        }
        let length = width * height * 4
        let buffer = UnsafeMutablePointer<UInt8>.allocate(capacity: length)
        buffer.initialize(repeating: 0, count: length)
        defer {
            buffer.update(repeating: 0, count: length)
            buffer.deallocate()
        }
        let info = CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue
        guard let context = CGContext(data: buffer, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4, space: space, bitmapInfo: info) else {
            done(ctx.raw, statusGone, nil, 0, 0, 0, 0)
            return
        }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        done(ctx.raw, statusOk, UnsafePointer(buffer), length, UInt32(width), UInt32(height), scale)
    }

    private static func status(of error: Error) -> Int32 {
        let ns = error as NSError
        if ns.domain == SCStreamErrorDomain, ns.code == SCStreamError.Code.userDeclined.rawValue {
            return statusDenied
        }
        return statusGone
    }
}

@_cdecl("inser_wc_available")
public func inser_wc_available() -> Bool {
    if #available(macOS 14.0, *) { return true }
    return false
}

@_cdecl("inser_wc_pick")
public func inser_wc_pick(_ ctx: UnsafeMutableRawPointer?, _ done: @escaping PickDone) {
    guard #available(macOS 14.0, *) else {
        done(ctx, statusUnavailable, 0, 0)
        return
    }
    WindowPicker.shared.pick(Context(raw: ctx), done)
}

@_cdecl("inser_wc_capture")
public func inser_wc_capture(_ selection: UInt64, _ ctx: UnsafeMutableRawPointer?, _ done: @escaping CaptureDone) {
    guard #available(macOS 14.0, *) else {
        done(ctx, statusUnavailable, nil, 0, 0, 0, 0)
        return
    }
    WindowPicker.shared.capture(selection, Context(raw: ctx), done)
}

@_cdecl("inser_wc_release")
public func inser_wc_release(_ selection: UInt64) {
    guard #available(macOS 14.0, *) else { return }
    WindowPicker.shared.release(selection)
}
