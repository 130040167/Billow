import AppIntents
import Foundation
import NetworkExtension

// Headless Rust intent execution entry points linked from libapp.a on iOS.
// Declared in global C namespace so Swift resolves them without a bridging header.
@_silgen_name("billow_ios_intent_execute")
private func billowIOSIntentExecute(_ request: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?

@_silgen_name("billow_ios_intent_free")
private func billowIOSIntentFree(_ pointer: UnsafeMutablePointer<CChar>?)

@available(iOS 16.0, *)
struct BillowIntentResponse: Decodable {
    /// What the action did; see `IosIntentOutcome` in src-tauri/src/ios_vpn.rs.
    struct Outcome: Decodable {
        var kind: String
        var mode: String?
        var profile: String?
        var group: String?
        var node: String?
    }

    struct Payload: Decodable {
        var outcome: Outcome?
        var needsReload: Bool?
        var needsReconnect: Bool?
        var version: String?
    }

    struct Failure: Decodable {
        var code: Int?
        var message: String?
        var domain: String?
        var reason: String?
    }

    var ok: Bool
    var data: Payload?
    var error: Failure?
}

/// Failures in the language of the system. Common ones have their own text; the
/// rest keep the detail the kernel or the system gave.
@available(iOS 16.0, *)
enum BillowIntentError: Error, CustomLocalizedStringResourceConvertible {
    case noProfile
    case resources
    case kernel
    case permission
    case network
    case busy
    case invalidRequest
    case profileNotFound
    case other(String)

    var localizedStringResource: LocalizedStringResource {
        switch self {
        case .noProfile: return "No profile is ready. Open Billow and connect once."
        case .resources: return "The profile files are not available. Open Billow and connect again."
        case .kernel: return "The kernel could not start. Check the profile in Billow."
        case .permission: return "Billow needs VPN permission. Open Billow and connect once."
        case .network: return "The network is unavailable."
        case .busy: return "The VPN did not respond in time. Try again."
        case .invalidRequest: return "Billow does not support this action."
        case .profileNotFound: return "This profile no longer exists in Billow."
        case .other(let detail): return "Billow could not finish the action: \(detail)"
        }
    }

    init(_ error: Error) {
        if let known = error as? BillowIntentError {
            self = known
            return
        }
        if let group = error as? AppGroupError {
            self = group == .missingVersion || group == .hostNotReady ? .noProfile : .resources
            return
        }
        let ns = error as NSError
        if BillowSurfaces.isPermissionError(error) {
            self = .permission
            return
        }
        guard ns.domain == BillowVPNError.domain, let code = BillowVPNError.Code(rawValue: ns.code) else {
            self = .other(ns.localizedDescription)
            return
        }
        switch code {
        case .resourceInvalid: self = .resources
        case .engineStartFailed, .engineNotAvailable: self = .kernel
        case .configurationMissing, .hostNotReady: self = .noProfile
        case .networkUnavailable: self = .network
        case .providerFailed, .engineStopped: self = .busy
        case .unsupportedCommand: self = .invalidRequest
        case .loopbackFailed, .tunnelSetupFailed: self = .other(ns.localizedDescription)
        }
    }

    init(_ failure: BillowIntentResponse.Failure?) {
        switch failure?.reason {
        case "profileNotFound": self = .profileNotFound
        case "unsupportedMode", "invalidRequest": self = .invalidRequest
        default: self = .other(failure?.message ?? "")
        }
    }

    /// Runs an action and words its failure. Cancellation passes through.
    static func wording<Value>(_ action: () async throws -> Value) async throws -> Value {
        do {
            return try await action()
        } catch let error as CancellationError {
            throw error
        } catch {
            throw BillowIntentError(error)
        }
    }
}

@available(iOS 16.0, *)
private enum BillowIntentBridge {
    /// Invokes `billow_ios_intent_execute` off the Swift cooperative thread pool
    /// so any nested `billow_mobile_request` callbacks from Rust cannot starve
    /// Swift Concurrency tasks.
    static func execute(_ request: [String: Any]) async throws -> BillowIntentResponse.Payload {
        let requestData: Data
        do {
            requestData = try JSONSerialization.data(withJSONObject: request)
        } catch {
            throw BillowVPNError.make(.configurationMissing, "Failed to encode intent request", underlying: error)
        }
        guard let requestJSON = String(data: requestData, encoding: .utf8) else {
            throw BillowVPNError.make(.configurationMissing, "Intent request is not valid UTF-8")
        }

        let replyJSON: String = try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                let rawPointer = requestJSON.withCString { cString in
                    billowIOSIntentExecute(cString)
                }
                guard let rawPointer else {
                    continuation.resume(throwing: BillowVPNError.make(
                        .providerFailed,
                        "Billow intent bridge returned no response"
                    ))
                    return
                }
                defer { billowIOSIntentFree(rawPointer) }
                continuation.resume(returning: String(cString: rawPointer))
            }
        }

        guard let replyData = replyJSON.data(using: .utf8),
              let response = try? JSONDecoder().decode(BillowIntentResponse.self, from: replyData) else {
            throw BillowVPNError.make(.providerFailed, "Billow intent bridge returned invalid JSON")
        }

        guard response.ok else { throw BillowIntentError(response.error) }

        let payload = response.data ?? BillowIntentResponse.Payload()
        let manager = BillowVPNManager.shared
        let engine = manager.selected()
        if payload.needsReconnect == true {
            let version: String
            if let explicit = payload.version, !explicit.isEmpty {
                version = explicit
            } else {
                guard let store = AppGroupStore(groupId: manager.appGroupId) else {
                    throw BillowVPNError.make(.resourceInvalid, "App Group unavailable (entitlement missing?)")
                }
                version = try store.activeVersion()
            }
            if try await manager.isConnected(engine: engine) {
                try await manager.disconnect()
            }
            try await manager.connect(engine: engine, requestedVersion: version)
        } else if payload.needsReload == true, try await manager.isConnected(engine: engine) {
            try await manager.reload(engine: engine)
        }
        return payload
    }

    static func shortcutsIndex() -> ShortcutsIndex {
        AppGroupStore(groupId: BillowVPNManager.shared.appGroupId)?.readShortcutsIndex() ?? ShortcutsIndex()
    }
}

@available(iOS 16.0, *)
enum BillowModeAppEnum: String, AppEnum {
    case rule
    case global
    case direct

    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Outbound Mode"

    static let caseDisplayRepresentations: [BillowModeAppEnum: DisplayRepresentation] = [
        .rule: "Rule",
        .global: "Global",
        .direct: "Direct",
    ]

    var displayName: String {
        switch self {
        case .rule: return String(localized: "Rule")
        case .global: return String(localized: "Global")
        case .direct: return String(localized: "Direct")
        }
    }
}

@available(iOS 16.0, *)
struct BillowProfileEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Billow Profile"
    static let defaultQuery = BillowProfileQuery()

    let id: String
    let name: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)")
    }
}

@available(iOS 16.0, *)
struct BillowProfileQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [BillowProfileEntity] {
        let wanted = Set(identifiers)
        return BillowIntentBridge.shortcutsIndex().profiles
            .filter { wanted.contains($0.id) }
            .map { BillowProfileEntity(id: $0.id, name: $0.name) }
    }

    func entities(matching string: String) async throws -> [BillowProfileEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines)
        let profiles = BillowIntentBridge.shortcutsIndex().profiles
        if needle.isEmpty {
            return profiles.map { BillowProfileEntity(id: $0.id, name: $0.name) }
        }
        return profiles
            .filter {
                $0.name.localizedCaseInsensitiveContains(needle)
                    || $0.id.localizedCaseInsensitiveContains(needle)
            }
            .map { BillowProfileEntity(id: $0.id, name: $0.name) }
    }

    func suggestedEntities() async throws -> [BillowProfileEntity] {
        BillowIntentBridge.shortcutsIndex().profiles
            .map { BillowProfileEntity(id: $0.id, name: $0.name) }
    }
}

@available(iOS 16.0, *)
struct BillowProxyGroupEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Billow Proxy Group"
    static let defaultQuery = BillowProxyGroupQuery()

    let id: String
    let name: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)")
    }
}

@available(iOS 16.0, *)
struct BillowProxyGroupQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [BillowProxyGroupEntity] {
        let wanted = Set(identifiers)
        return BillowIntentBridge.shortcutsIndex().groups
            .filter { wanted.contains($0.name) }
            .map { BillowProxyGroupEntity(id: $0.name, name: $0.name) }
    }

    func entities(matching string: String) async throws -> [BillowProxyGroupEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines)
        let groups = BillowIntentBridge.shortcutsIndex().groups
        if needle.isEmpty {
            return groups.map { BillowProxyGroupEntity(id: $0.name, name: $0.name) }
        }
        return groups
            .filter { $0.name.localizedCaseInsensitiveContains(needle) }
            .map { BillowProxyGroupEntity(id: $0.name, name: $0.name) }
    }

    func suggestedEntities() async throws -> [BillowProxyGroupEntity] {
        BillowIntentBridge.shortcutsIndex().groups
            .map { BillowProxyGroupEntity(id: $0.name, name: $0.name) }
    }
}

@available(iOS 16.0, *)
struct BillowProxyNodeEntity: AppEntity {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Billow Proxy Node"
    static let defaultQuery = BillowProxyNodeQuery()

    let id: String
    let group: String
    let name: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)", subtitle: "\(group)")
    }
}

@available(iOS 16.0, *)
struct BillowProxyNodeQuery: EntityStringQuery {
    func entities(for identifiers: [String]) async throws -> [BillowProxyNodeEntity] {
        BillowIntentBridge.shortcutsIndex().nodeRefs(forIdentifiers: identifiers)
            .map { BillowProxyNodeEntity(id: $0.id, group: $0.group, name: $0.name) }
    }

    func entities(matching string: String) async throws -> [BillowProxyNodeEntity] {
        let needle = string.trimmingCharacters(in: .whitespacesAndNewlines)
        let refs = BillowIntentBridge.shortcutsIndex().allNodeRefs()
        if needle.isEmpty {
            return refs.map { BillowProxyNodeEntity(id: $0.id, group: $0.group, name: $0.name) }
        }
        return refs
            .filter {
                $0.name.localizedCaseInsensitiveContains(needle)
                    || $0.group.localizedCaseInsensitiveContains(needle)
            }
            .map { BillowProxyNodeEntity(id: $0.id, group: $0.group, name: $0.name) }
    }

    func suggestedEntities() async throws -> [BillowProxyNodeEntity] {
        BillowIntentBridge.shortcutsIndex().allNodeRefs()
            .map { BillowProxyNodeEntity(id: $0.id, group: $0.group, name: $0.name) }
    }
}

/// Starts the prepared profile.
@available(iOS 16.0, *)
private func connectActiveVersion(_ manager: BillowVPNManager, _ engine: BillowVPNManager.Engine) async throws {
    guard let store = AppGroupStore(groupId: manager.appGroupId) else { throw AppGroupError.missingGroup }
    try await manager.connect(engine: engine, requestedVersion: try store.activeVersion())
}

/// App Intents surfaced in iOS Shortcuts and Siri. Type names, parameter names,
/// enum values and entity ids are stored in people's shortcuts and must not
/// change; the texts are keys of localization/app. They reuse `BillowVPNManager`
/// and the headless Rust C-ABI bridge so background execution works without
/// opening the app UI.
@available(iOS 16.0, *)
struct ToggleBillowVPNIntent: AppIntent {
    static let title: LocalizedStringResource = "Toggle Billow VPN"
    static let description = IntentDescription("Connect or disconnect Billow VPN.")
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let manager = BillowVPNManager.shared
        let engine = manager.selected()
        let connected = try await BillowIntentError.wording {
            if try await manager.isConnected(engine: engine) {
                try await manager.disconnect()
                return false
            }
            try await connectActiveVersion(manager, engine)
            return true
        }
        return .result(dialog: connected ? "Billow VPN connected." : "Billow VPN disconnected.")
    }
}

@available(iOS 16.0, *)
struct ConnectBillowVPNIntent: AppIntent {
    static let title: LocalizedStringResource = "Connect Billow VPN"
    static let description = IntentDescription("Start the Billow Packet Tunnel.")
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let manager = BillowVPNManager.shared
        let engine = manager.selected()
        let started = try await BillowIntentError.wording {
            if try await manager.isConnected(engine: engine) { return false }
            try await connectActiveVersion(manager, engine)
            return true
        }
        return .result(dialog: started ? "Billow VPN connected." : "Billow VPN is already connected.")
    }
}

@available(iOS 16.0, *)
struct DisconnectBillowVPNIntent: AppIntent {
    static let title: LocalizedStringResource = "Disconnect Billow VPN"
    static let description = IntentDescription("Stop any active Billow Packet Tunnel.")
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ProvidesDialog {
        try await BillowIntentError.wording { try await BillowVPNManager.shared.disconnect() }
        return .result(dialog: "Billow VPN disconnected.")
    }
}

@available(iOS 16.0, *)
struct BillowVPNStatusIntent: AppIntent {
    static let title: LocalizedStringResource = "Get Billow VPN Status"
    static let description = IntentDescription("Check whether Billow VPN is connected.")
    static let openAppWhenRun = false

    func perform() async throws -> some IntentResult & ReturnsValue<Bool> & ProvidesDialog {
        let manager = BillowVPNManager.shared
        let engine = manager.selected()
        let connected = try await BillowIntentError.wording { try await manager.isConnected(engine: engine) }
        let message = connected
            ? IntentDialog("Billow VPN is connected.")
            : IntentDialog("Billow VPN is disconnected.")
        return .result(value: connected, dialog: message)
    }
}

@available(iOS 16.0, *)
struct SetBillowModeIntent: AppIntent {
    static let title: LocalizedStringResource = "Set Billow Mode"
    static let description = IntentDescription("Switch Billow outbound mode between Rule, Global, and Direct.")
    static let openAppWhenRun = false

    @Parameter(title: "Mode")
    var mode: BillowModeAppEnum

    static var parameterSummary: some ParameterSummary {
        Summary("Set Billow mode to \(\.$mode)")
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let payload = try await BillowIntentError.wording {
            try await BillowIntentBridge.execute([
                "action": "setMode",
                "mode": mode.rawValue,
            ])
        }
        let applied = payload.outcome?.mode.flatMap(BillowModeAppEnum.init(rawValue:)) ?? mode
        return .result(dialog: "Billow mode set to \(applied.displayName).")
    }
}

@available(iOS 16.0, *)
struct SwitchBillowProfileIntent: AppIntent {
    static let title: LocalizedStringResource = "Switch Billow Profile"
    static let description = IntentDescription("Switch the active Billow profile in the background.")
    static let openAppWhenRun = false

    @Parameter(title: "Profile")
    var profile: BillowProfileEntity

    static var parameterSummary: some ParameterSummary {
        Summary("Switch Billow to \(\.$profile)")
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let payload = try await BillowIntentError.wording {
            try await BillowIntentBridge.execute([
                "action": "switchProfile",
                "profileId": profile.id,
                "profileName": profile.name,
            ])
        }
        return .result(dialog: "Switched Billow profile to \(payload.outcome?.profile ?? profile.name).")
    }
}

@available(iOS 16.0, *)
struct SelectBillowNodeIntent: AppIntent {
    static let title: LocalizedStringResource = "Select Billow Node"
    static let description = IntentDescription("Select a proxy node in a Billow proxy group in the background.")
    static let openAppWhenRun = false

    @Parameter(title: "Group")
    var group: BillowProxyGroupEntity

    @Parameter(title: "Node")
    var node: BillowProxyNodeEntity

    static var parameterSummary: some ParameterSummary {
        Summary("Select \(\.$node) in \(\.$group)")
    }

    func perform() async throws -> some IntentResult & ProvidesDialog {
        let payload = try await BillowIntentError.wording {
            try await BillowIntentBridge.execute([
                "action": "selectNode",
                "group": group.name,
                "node": node.name,
            ])
        }
        let selected = payload.outcome?.node ?? node.name
        return .result(dialog: "Selected \(selected) in \(payload.outcome?.group ?? group.name).")
    }
}

@available(iOS 16.0, *)
struct BillowShortcutsProvider: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: ToggleBillowVPNIntent(),
            phrases: [
                "Toggle \(.applicationName)",
                "Toggle \(.applicationName) VPN",
            ]
        )
        AppShortcut(
            intent: ConnectBillowVPNIntent(),
            phrases: [
                "Connect \(.applicationName)",
                "Start \(.applicationName) VPN",
            ]
        )
        AppShortcut(
            intent: DisconnectBillowVPNIntent(),
            phrases: [
                "Disconnect \(.applicationName)",
                "Stop \(.applicationName) VPN",
            ]
        )
        AppShortcut(
            intent: BillowVPNStatusIntent(),
            phrases: [
                "Check \(.applicationName) status",
            ]
        )
        AppShortcut(
            intent: SetBillowModeIntent(),
            phrases: [
                "Set \(.applicationName) mode to \(\.$mode)",
                "Switch \(.applicationName) to \(\.$mode) mode",
            ]
        )
    }
}
