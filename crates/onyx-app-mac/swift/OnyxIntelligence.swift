// Apple Intelligence for Onyx: the on-device model through Apple's Foundation Models framework,
// exposed to Rust as a few C functions (`apple.rs` declares them). The model runs inside macOS,
// not in Onyx, and nothing leaves the Mac.
//
// Built by `build.rs` only when the SDK has FoundationModels; Onyx is weak-linked against it, so
// it still launches on macOS 15, where `onyx_intelligence_status` reports the OS as too old.

import Foundation

#if canImport(FoundationModels)
import FoundationModels
#endif

/// Called with the reply so far (each call replaces the last).
public typealias OnyxTextCallback = @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?) -> Void
/// Called once at the end: the full reply, or nil and an error code (see `apple.rs`).
public typealias OnyxDoneCallback = @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Void

/// Status codes, matched by `apple::Status`.
private enum Status: Int32 {
    case available = 0
    case deviceNotEligible = 1
    case notEnabled = 2
    case modelNotReady = 3
    case unavailable = 4
    case osTooOld = 5
}

@_cdecl("onyx_intelligence_status")
public func onyxIntelligenceStatus() -> Int32 {
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) {
        switch SystemLanguageModel.default.availability {
        case .available:
            return Status.available.rawValue
        case .unavailable(.deviceNotEligible):
            return Status.deviceNotEligible.rawValue
        case .unavailable(.appleIntelligenceNotEnabled):
            return Status.notEnabled.rawValue
        case .unavailable(.modelNotReady):
            return Status.modelNotReady.rawValue
        case .unavailable:
            return Status.unavailable.rawValue
        }
    }
    #endif
    return Status.osTooOld.rawValue
}

/// The caller's context pointer, carried across the task as a plain address.
private struct Context: @unchecked Sendable {
    let address: UInt
    let onText: OnyxTextCallback
    let onDone: OnyxDoneCallback

    var pointer: UnsafeMutableRawPointer? { UnsafeMutableRawPointer(bitPattern: address) }

    func text(_ s: String) {
        s.withCString { onText(pointer, $0) }
    }

    func done(_ s: String) {
        s.withCString { onDone(pointer, $0, nil) }
    }

    func fail(_ code: String) {
        code.withCString { onDone(pointer, nil, $0) }
    }
}

/// Running replies by id, so Stop can cancel one.
private final class Running: @unchecked Sendable {
    static let shared = Running()
    private let lock = NSLock()
    private var tasks: [UInt64: Task<Void, Never>] = [:]
    private var next: UInt64 = 1

    func add(_ make: (UInt64) -> Task<Void, Never>) -> UInt64 {
        lock.lock()
        defer { lock.unlock() }
        let id = next
        next += 1
        tasks[id] = make(id)
        return id
    }

    func remove(_ id: UInt64) {
        lock.lock()
        tasks[id] = nil
        lock.unlock()
    }

    func cancel(_ id: UInt64) {
        lock.lock()
        let task = tasks.removeValue(forKey: id)
        lock.unlock()
        task?.cancel()
    }
}

#if canImport(FoundationModels)
/// The plan's shape, given to the model so its reply always parses: every tab, in order, with
/// the folder it goes in (a small model labels tabs far better than it lists tab numbers). Built
/// at runtime: the `@Generable` macro needs Xcode; this builds with the Command Line Tools too.
@available(macOS 26.0, *)
private func planSchema(count: Int) throws -> GenerationSchema {
    let tab = DynamicGenerationSchema(
        name: "Tab",
        description: "One tab from the list and its folder",
        properties: [
            .init(
                name: "title",
                description: "The tab's title, copied from the list",
                schema: DynamicGenerationSchema(type: String.self)
            ),
            .init(
                name: "about",
                description: "What the tab is about, in two or three words",
                schema: DynamicGenerationSchema(type: String.self)
            ),
            .init(
                name: "folder",
                description: "The folder it goes in, one to three words, or None",
                schema: DynamicGenerationSchema(type: String.self)
            ),
        ]
    )
    let plan = DynamicGenerationSchema(
        name: "Plan",
        description: "Every tab in the list, in order, with its folder",
        properties: [
            .init(
                name: "tabs",
                description: "Every tab in the list, in the same order",
                schema: DynamicGenerationSchema(
                    arrayOf: DynamicGenerationSchema(referenceTo: "Tab"),
                    minimumElements: count,
                    maximumElements: count
                )
            ),
        ]
    )
    return try GenerationSchema(root: plan, dependencies: [tab])
}

/// An error as a short code for Rust to word.
@available(macOS 26.0, *)
private func code(_ error: Error) -> String {
    if error is CancellationError { return "cancelled" }
    if let e = error as? LanguageModelSession.GenerationError {
        switch e {
        case .exceededContextWindowSize: return "too_long"
        case .guardrailViolation: return "guardrail"
        case .unsupportedLanguageOrLocale: return "language"
        case .assetsUnavailable: return "not_ready"
        case .rateLimited, .concurrentRequests: return "busy"
        case .refusal: return "refused"
        default: return "other: \(e.localizedDescription)"
        }
    }
    return "other: \(error.localizedDescription)"
}
#endif

/// Answers `prompt` under `instructions`, streaming the reply. Returns an id for
/// `onyx_intelligence_cancel`, or 0 when the model can't run (then `onDone` has been called).
@_cdecl("onyx_intelligence_respond")
public func onyxIntelligenceRespond(
    _ instructions: UnsafePointer<CChar>,
    _ prompt: UnsafePointer<CChar>,
    _ ctx: UnsafeMutableRawPointer?,
    _ onText: OnyxTextCallback,
    _ onDone: OnyxDoneCallback
) -> UInt64 {
    let context = Context(address: UInt(bitPattern: ctx), onText: onText, onDone: onDone)
    let instructions = String(cString: instructions)
    let prompt = String(cString: prompt)
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) {
        return Running.shared.add { id in
            Task.detached(priority: .userInitiated) {
                defer { Running.shared.remove(id) }
                do {
                    let session = LanguageModelSession(instructions: instructions)
                    var last = ""
                    for try await snapshot in session.streamResponse(to: prompt, options: GenerationOptions(sampling: .greedy)) {
                        try Task.checkCancellation()
                        last = snapshot.content
                        context.text(last)
                    }
                    context.done(last)
                } catch {
                    context.fail(code(error))
                }
            }
        }
    }
    #endif
    context.fail("unavailable")
    return 0
}

/// Proposes folders for numbered tabs, as JSON `{"folders":[{"name":…,"tabs":[…]}],"close":[…]}`
/// (the shape `onyx_ai::organize::parse_plan` reads). Returns an id, or 0 as above.
@_cdecl("onyx_intelligence_organize")
public func onyxIntelligenceOrganize(
    _ instructions: UnsafePointer<CChar>,
    _ prompt: UnsafePointer<CChar>,
    _ count: Int32,
    _ ctx: UnsafeMutableRawPointer?,
    _ onText: OnyxTextCallback,
    _ onDone: OnyxDoneCallback
) -> UInt64 {
    let context = Context(address: UInt(bitPattern: ctx), onText: onText, onDone: onDone)
    let instructions = String(cString: instructions)
    let prompt = String(cString: prompt)
    let count = max(Int(count), 1)
    #if canImport(FoundationModels)
    if #available(macOS 26.0, *) {
        return Running.shared.add { id in
            Task.detached(priority: .userInitiated) {
                defer { Running.shared.remove(id) }
                do {
                    let session = LanguageModelSession(instructions: instructions)
                    let reply = try await session.respond(to: prompt, schema: try planSchema(count: count))
                    try Task.checkCancellation()
                    context.done(reply.content.jsonString)
                } catch {
                    context.fail(code(error))
                }
            }
        }
    }
    #endif
    context.fail("unavailable")
    return 0
}

@_cdecl("onyx_intelligence_cancel")
public func onyxIntelligenceCancel(_ id: UInt64) {
    Running.shared.cancel(id)
}
