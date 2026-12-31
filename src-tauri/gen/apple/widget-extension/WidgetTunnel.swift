import Foundation
import NetworkExtension

/// Identity of this edition, from the extension's own Info.plist.
enum WidgetEnvironment {
    static let edition = info("BillowEdition") ?? "mihomo"
    static let appGroup = info("BillowAppGroup") ?? "group.app.billow.client"

    static var root: URL? {
        FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup)
    }

    static var state: WidgetSharedState? {
        root.flatMap { WidgetSharedState.read(root: $0, edition: edition) }
    }

    /// The id the host recorded, which is still right after re-signing.
    static var tunnelId: String? { state?.tunnelId ?? info("BillowTunnelBundleId") }

    private static func info(_ key: String) -> String? {
        (Bundle.main.object(forInfoDictionaryKey: key) as? String).flatMap { $0.isEmpty ? nil : $0 }
    }
}

/// Why the tunnel is not or cannot be connected from here.
enum WidgetProblem: Error, Equatable {
    /// Billow has not prepared a profile yet.
    case noProfile
    /// No VPN configuration exists. Only the app creates one, because saving the
    /// first one shows the system permission dialog.
    case notAuthorized
    case resources
    case engine
    case network
    case failed
    /// The system did not let the extension read the VPN configuration.
    case unreadable

    /// Status codes are `BillowVPNError.Code`. The recorded message is not shown:
    /// it is English and may name servers.
    init(statusCode: Int?) {
        switch statusCode {
        case 1: self = .resources
        case 2, 4: self = .engine
        case 5: self = .network
        default: self = .failed
        }
    }
}

/// Reads, starts and stops the packet tunnel from the widget extension. It only
/// uses VPN configurations the app already saved and never creates one.
enum WidgetTunnel {
    enum Link: Equatable {
        case connected
        case connecting
        case disconnected
    }

    /// `providerConfiguration` keys that identify the tunnel. The rest are tuning
    /// values of an earlier start, which must not override the current profile.
    private static let identityKeys: Set<String> = ["appGroup", "configVersion", "extensionId"]

    private struct ActiveVersion: Decodable { var active: String }
    private struct Manifest: Decodable { var engines: [String] }
    private struct ProviderFailure: Decodable {
        var lastError: String?
        var errorCode: Int?
    }

    static func managers() async throws -> [NETunnelProviderManager] {
        let all: [NETunnelProviderManager] = try await withCheckedThrowingContinuation { continuation in
            NETunnelProviderManager.loadAllFromPreferences { managers, error in
                if let error {
                    continuation.resume(throwing: error)
                } else {
                    // The list is nil without an error when nothing was saved.
                    continuation.resume(returning: managers ?? [])
                }
            }
        }
        guard let tunnelId = WidgetEnvironment.tunnelId else { return [] }
        return all.filter {
            ($0.protocolConfiguration as? NETunnelProviderProtocol)?.providerBundleIdentifier == tunnelId
        }
    }

    /// Older versions could leave several configurations for one tunnel, so the
    /// one in use wins.
    static func preferred(_ managers: [NETunnelProviderManager]) -> NETunnelProviderManager? {
        managers.first { link(of: $0) == .connected }
            ?? managers.first { link(of: $0) == .connecting }
            ?? managers.first { $0.connection.status != .invalid }
            ?? managers.first
    }

    static func link(of manager: NETunnelProviderManager) -> Link {
        switch manager.connection.status {
        case .connected: return .connected
        case .connecting, .reasserting: return .connecting
        default: return .disconnected
        }
    }

    /// Fails with the reason when the resources for a start are missing.
    static func checkResources() throws {
        guard let root = WidgetEnvironment.root,
              let data = try? Data(contentsOf: root.appendingPathComponent("current.json")),
              let version = try? JSONDecoder().decode(ActiveVersion.self, from: data).active,
              !version.isEmpty else {
            throw WidgetProblem.noProfile
        }
        let manifest = root.appendingPathComponent("versions", isDirectory: true)
            .appendingPathComponent(version, isDirectory: true)
            .appendingPathComponent("manifest.json")
        guard let body = try? Data(contentsOf: manifest),
              let engines = try? JSONDecoder().decode(Manifest.self, from: body).engines,
              engines.contains(WidgetEnvironment.edition) else {
            throw WidgetProblem.resources
        }
    }

    /// The failure the tunnel recorded when it last stopped, if it did not stop
    /// on request.
    static func lastFailure() -> WidgetProblem? {
        guard let root = WidgetEnvironment.root,
              let data = try? Data(contentsOf: root.appendingPathComponent("status/\(WidgetEnvironment.edition).json")),
              let status = try? JSONDecoder().decode(ProviderFailure.self, from: data),
              status.lastError != nil else {
            return nil
        }
        return WidgetProblem(statusCode: status.errorCode)
    }

    static func set(connected: Bool) async throws {
        if connected {
            try await connect()
        } else {
            try await disconnect()
        }
    }

    private static func connect() async throws {
        guard let manager = preferred(try await managers()) else { throw WidgetProblem.notAuthorized }
        guard link(of: manager) == .disconnected else { return }
        try checkResources()
        guard let proto = manager.protocolConfiguration as? NETunnelProviderProtocol else {
            throw WidgetProblem.notAuthorized
        }
        proto.providerConfiguration = proto.providerConfiguration?.filter { identityKeys.contains($0.key) }
        manager.protocolConfiguration = proto
        manager.isEnabled = true
        try await manager.saveToPreferences()
        try await manager.loadFromPreferences()
        try manager.connection.startVPNTunnel()
        do {
            try await waitUntilConnected(manager)
        } catch {
            // Without this On-Demand would keep retrying a tunnel that fails.
            try? await pauseOnDemand(manager)
            manager.connection.stopVPNTunnel()
            throw error
        }
        // Give back the automation a manual disconnect paused. The rules are
        // still on the manager.
        let wanted = UserDefaults(suiteName: WidgetEnvironment.appGroup)?
            .bool(forKey: BillowSurfaces.onDemandEnabledKey) ?? false
        if wanted, !manager.isOnDemandEnabled, !(manager.onDemandRules ?? []).isEmpty {
            manager.isOnDemandEnabled = true
            try await manager.saveToPreferences()
        }
    }

    private static func disconnect() async throws {
        let managers = try await Self.managers()
        // On-Demand first, or the system reconnects right after the stop.
        for manager in managers { try await pauseOnDemand(manager) }
        for manager in managers {
            manager.connection.stopVPNTunnel()
        }
        let deadline = Date().addingTimeInterval(5)
        while managers.contains(where: { ![.disconnected, .invalid].contains($0.connection.status) }) {
            guard Date() < deadline else { throw WidgetProblem.failed }
            try await Task.sleep(nanoseconds: 200_000_000)
        }
    }

    private static func pauseOnDemand(_ manager: NETunnelProviderManager) async throws {
        guard manager.isOnDemandEnabled else { return }
        manager.isOnDemandEnabled = false
        try await manager.saveToPreferences()
    }

    /// The system ends an intent after about 30 seconds.
    private static func waitUntilConnected(_ manager: NETunnelProviderManager) async throws {
        let deadline = Date().addingTimeInterval(20)
        var started = false
        while Date() < deadline {
            switch manager.connection.status {
            case .connected: return
            case .invalid: throw WidgetProblem.notAuthorized
            case .disconnected: if started { throw lastFailure() ?? WidgetProblem.failed }
            default: started = true
            }
            try await Task.sleep(nanoseconds: 200_000_000)
        }
        throw WidgetProblem.failed
    }
}
