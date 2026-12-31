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

    /// The system ends an intent after about 30 seconds. This counts from the tap
    /// and leaves room to stop the tunnel and read the final state.
    private static let startLimit: TimeInterval = 20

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

    /// Fails with the reason when the profile or the resources for a start are
    /// missing. Before the app has shared its state only the resources can tell.
    static func checkResources() throws {
        if WidgetEnvironment.state?.hasProfile == false { throw WidgetProblem.noProfile }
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

    /// Why the last start failed or the tunnel ended, unless that was on request.
    static func lastFailure() -> WidgetProblem? {
        guard let root = WidgetEnvironment.root else { return nil }
        let edition = WidgetEnvironment.edition
        return WidgetTunnelRecord.reason(tunnel: WidgetTunnelRecord.read(root: root, edition: edition),
                                         start: WidgetStartFailure.read(root: root, edition: edition))
    }

    /// Keeps the reason for the next redraw, which can happen in another process.
    private static func record(_ error: Error) -> WidgetProblem {
        let problem = WidgetProblem(startError: error)
        if let root = WidgetEnvironment.root {
            try? WidgetStartFailure(reason: problem, at: Date()).write(root: root, edition: WidgetEnvironment.edition)
        }
        return problem
    }

    static func set(connected: Bool) async throws {
        if connected {
            try await connect()
        } else {
            try await disconnect()
        }
    }

    private static func connect() async throws {
        let began = Date()
        let saved: NETunnelProviderManager?
        do {
            saved = preferred(try await managers())
        } catch {
            throw record(error)
        }
        // What is missing up to here shows without a record, and a record would
        // outlive the repair.
        guard let manager = saved else { throw WidgetProblem.notAuthorized }
        guard link(of: manager) == .disconnected else { return }
        try checkResources()
        guard let proto = manager.protocolConfiguration as? NETunnelProviderProtocol else {
            throw WidgetProblem.notAuthorized
        }
        if let root = WidgetEnvironment.root {
            WidgetStartFailure.clear(root: root, edition: WidgetEnvironment.edition)
        }
        proto.providerConfiguration = proto.providerConfiguration?.filter { identityKeys.contains($0.key) }
        manager.protocolConfiguration = proto
        manager.isEnabled = true
        var accepted = false
        let deadline = began.addingTimeInterval(startLimit)
        do {
            // A tunnel that is still stopping has yet to write its record, which
            // would read as the end of this start.
            while manager.connection.status == .disconnecting, Date() < deadline {
                try await Task.sleep(nanoseconds: 200_000_000)
            }
            // A start now would be given up at once, and it could still reach the
            // tunnel, which would then remove the reason recorded here.
            guard Date() < deadline else { throw WidgetProblem.timeout }
            let launched = Date()
            try await manager.saveToPreferences()
            try await manager.loadFromPreferences()
            try manager.connection.startVPNTunnel()
            accepted = true
            guard try await waitUntilConnected(manager, since: launched, until: deadline) else { return }
        } catch {
            // First, because the system may end the intent during the cleanup.
            let problem = record(error)
            if accepted {
                // Without this On-Demand would keep retrying a tunnel that fails.
                try? await pauseOnDemand(manager)
                manager.connection.stopVPNTunnel()
            }
            throw problem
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
        // A timed out start can connect after all, so its reason may still be here.
        if let root = WidgetEnvironment.root {
            WidgetStartFailure.clear(root: root, edition: WidgetEnvironment.edition)
        }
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

    /// False when someone stopped the tunnel meanwhile, which is not a failure.
    private static func waitUntilConnected(_ manager: NETunnelProviderManager, since began: Date,
                                           until deadline: Date) async throws -> Bool {
        var started = false
        while Date() < deadline {
            switch manager.connection.status {
            case .connected: return true
            case .invalid: throw WidgetProblem.notAuthorized
            case .disconnected:
                // A start can also end between two looks at the state.
                guard started || end(since: began) != nil else { break }
                // The tunnel finishes its record while the state already changes.
                try await Task.sleep(nanoseconds: 300_000_000)
                switch end(since: began) {
                case .failed(let problem)?: throw problem
                case .stopped?: return false
                case nil:
                    // No word from the tunnel: it crashed, or was stopped before it
                    // ran. The system has an error for the first only.
                    guard let error = await lastDisconnectError(manager.connection) else { return false }
                    throw error
                }
            default: started = true
            }
            try await Task.sleep(nanoseconds: 200_000_000)
        }
        throw WidgetProblem.timeout
    }

    private static func end(since began: Date) -> WidgetTunnelRecord.End? {
        guard let root = WidgetEnvironment.root else { return nil }
        return WidgetTunnelRecord.read(root: root, edition: WidgetEnvironment.edition)?.end(since: began)
    }

    private static func lastDisconnectError(_ connection: NEVPNConnection) async -> Error? {
        // Buttons in widgets need iOS 17, so no start comes from an older system.
        guard #available(iOS 16.0, *) else { return WidgetProblem.failed }
        return await withCheckedContinuation { continuation in
            connection.fetchLastDisconnectError { continuation.resume(returning: $0) }
        }
    }
}
