import Foundation
import NetworkExtension
import SwiftUI
import WidgetKit

/// One moment of the widget: the system's connection state plus what the app
/// last shared.
struct BillowEntry: TimelineEntry {
    enum Status: Equatable {
        case link(WidgetTunnel.Link)
        case problem(WidgetProblem)
    }

    var date: Date
    var status: Status
    var state: WidgetSharedState?

    static let sample = BillowEntry(date: Date(), status: .link(.disconnected), state: nil)

    /// Right after a start or stop the system can still report the change in
    /// progress, so wait a moment for the final state.
    static func current() async -> BillowEntry {
        let state = WidgetEnvironment.state
        do {
            let manager = WidgetTunnel.preferred(try await WidgetTunnel.managers())
            var attempts = 0
            while let manager, attempts < 15,
                  [.connecting, .disconnecting, .reasserting].contains(manager.connection.status) {
                attempts += 1
                try await Task.sleep(nanoseconds: 200_000_000)
            }
            return BillowEntry(date: Date(), status: status(of: manager), state: state)
        } catch {
            return BillowEntry(date: Date(), status: .problem(.unreadable), state: state)
        }
    }

    /// Switches the tunnel for a widget or control. The system reads the state
    /// again once an intent returns, so a failure the new state explains returns
    /// normally: the toggle goes back to off and shows the reason.
    static func toggle(connected: Bool) async throws {
        defer { BillowSurfaces.refresh() }
        do {
            try await WidgetTunnel.set(connected: connected)
        } catch {
            guard case .problem = await current().status else { throw error }
        }
    }

    private static func status(of manager: NETunnelProviderManager?) -> Status {
        if let manager {
            let link = WidgetTunnel.link(of: manager)
            if link != .disconnected { return .link(link) }
        }
        do {
            try WidgetTunnel.checkResources()
        } catch {
            // The first connection prepares the profile. Without a name there is
            // no profile at all; with one, Billow has to connect once.
            guard WidgetEnvironment.state?.hasProfile == true else { return .problem(.noProfile) }
            return .problem(manager == nil ? .notAuthorized : .resources)
        }
        guard manager != nil else { return .problem(.notAuthorized) }
        return WidgetTunnel.lastFailure().map(Status.problem) ?? .link(.disconnected)
    }
}

/// Wording and links. Keys are in localization/widget.
extension BillowEntry {
    var title: LocalizedStringKey {
        switch status {
        case .link(.connected): return "Connected"
        case .link(.connecting): return "Connecting"
        case .link(.disconnected): return "Not Connected"
        case .problem(.noProfile): return "No Profile"
        case .problem(.notAuthorized): return "Connect in Billow"
        case .problem(.unreadable): return "Status Unavailable"
        case .problem: return "Connection Failed"
        }
    }

    /// What to do about a problem.
    var hint: LocalizedStringKey? {
        switch status {
        case .link: return nil
        case .problem(let problem): return problem.hint
        }
    }

    var isConnected: Bool { status == .link(.connected) }

    var symbol: String {
        switch status {
        case .link(.connected): return "checkmark.shield.fill"
        case .link(.connecting): return "shield.lefthalf.filled"
        case .link(.disconnected): return "shield.slash"
        case .problem: return "exclamationmark.shield"
        }
    }

    /// Whether a start or stop can work from here. Everything else opens Billow.
    var canToggle: Bool {
        switch status {
        case .link(.connecting): return false
        case .link: return true
        case .problem(let problem): return problem.canRetry
        }
    }

    /// Pages `billow://open/<page>` accepts; see `LINK_PAGES` in src-tauri/src/lib.rs.
    var page: URL? {
        switch status {
        case .problem(.noProfile): return URL(string: "billow://open/profiles")
        case .problem(let problem) where problem.canRetry: return URL(string: "billow://open/diagnostics")
        default: return URL(string: "billow://open/home")
        }
    }

    /// The exit node. Direct mode has none.
    var node: Text? {
        if state?.mode == "direct" { return Text("Direct") }
        return state?.node.map { Text(verbatim: $0) }
    }

    var profile: Text? {
        if let name = state?.profile { return Text(verbatim: name) }
        return state?.customProfile == true ? Text("Custom Nodes") : nil
    }

    var usageText: String? { state?.usage(on: date).map(Self.bytes) }

    var remaining: Text? {
        guard let quota = state?.quota else { return nil }
        if let expire = quota.expire, Date(timeIntervalSince1970: TimeInterval(expire)) <= date {
            return Text("Expired")
        }
        guard let total = quota.total else { return nil }
        let used = quota.used ?? 0
        return Text(verbatim: Self.bytes(total > used ? total - used : 0))
    }

    private static func bytes(_ value: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: value), countStyle: .binary)
    }
}

extension WidgetProblem {
    var hint: LocalizedStringKey {
        switch self {
        case .noProfile: return "Add a profile in Billow"
        case .notAuthorized: return "The VPN configuration is unavailable"
        case .resources: return "Reconnect in Billow to prepare the profile"
        case .engine: return "The kernel could not start"
        case .network: return "The network is unavailable"
        case .timeout: return "The connection timed out"
        case .failed: return "Open Billow for details"
        case .unreadable: return "Open Billow to check"
        }
    }

    var canRetry: Bool {
        switch self {
        case .engine, .network, .timeout, .failed: return true
        case .noProfile, .notAuthorized, .resources, .unreadable: return false
        }
    }
}
