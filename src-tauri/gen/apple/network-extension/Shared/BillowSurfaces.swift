import Foundation
import NetworkExtension
#if os(iOS)
import WidgetKit
#endif

/// Names shared by the host, the packet tunnels and the widget extension. The
/// widget target compiles this file and nothing else from network-extension/, so
/// it must stay free of engine, Rust and UI code.
enum BillowSurfaces {
    static let widgetKind = "app.billow.client.status"
    static let controlKind = "app.billow.client.toggle"
    /// On-Demand intent in the App Group defaults. A manual disconnect pauses
    /// On-Demand on the manager and leaves this untouched.
    static let onDemandEnabledKey = "onDemandEnabled"

    /// Asks the system to redraw the widgets and the Control Center toggle. They
    /// read the connection state themselves.
    static func refresh(after delay: TimeInterval = 0) {
        #if os(iOS)
        guard delay <= 0 else {
            DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + delay) { refresh() }
            return
        }
        WidgetCenter.shared.reloadTimelines(ofKind: widgetKind)
        if #available(iOS 18.0, *) {
            ControlCenter.shared.reloadControls(ofKind: controlKind)
        }
        #endif
    }

    /// Whether the system refused to read or save the VPN configuration, which is
    /// what a missing permission looks like. The other codes of the domain, such as
    /// a failed connection or a stale configuration, need different advice.
    static func isPermissionError(_ error: Error) -> Bool {
        let ns = error as NSError
        return ns.domain == NEVPNErrorDomain && ns.code == NEVPNError.configurationReadWriteFailed.rawValue
    }
}

/// What the app tells the widgets: `<App Group>/widget/<edition>.json`. The JSON
/// comes from `WidgetState` in src-tauri/src/ios_vpn.rs and holds names and
/// counters only, never links or passwords.
struct WidgetSharedState: Codable, Equatable {
    struct Usage: Codable, Equatable {
        /// Local calendar date, `yyyy-MM-dd`.
        var date: String
        var bytes: UInt64
    }

    struct Quota: Codable, Equatable {
        var used: UInt64?
        var total: UInt64?
        /// Unix seconds.
        var expire: UInt64?
    }

    var profile: String?
    var customProfile: Bool?
    var mode: String?
    var node: String?
    var today: Usage?
    var todayKnown: Bool?
    var quota: Quota?
    var updatedAtMs: UInt64?
    /// Bundle id of this edition's packet tunnel, added by the host. Re-signing
    /// can change it, so the widget does not derive it from its own id.
    var tunnelId: String?

    static func url(root: URL, edition: String) -> URL {
        root.appendingPathComponent("widget", isDirectory: true).appendingPathComponent("\(edition).json")
    }

    static func read(root: URL, edition: String) -> WidgetSharedState? {
        guard let data = try? Data(contentsOf: url(root: root, edition: edition)) else { return nil }
        return try? JSONDecoder().decode(WidgetSharedState.self, from: data)
    }

    func write(root: URL, edition: String) throws {
        let target = Self.url(root: root, edition: edition)
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(),
                                                withIntermediateDirectories: true)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        try encoder.encode(self).write(to: target, options: .atomic)
    }

    /// False once the profile in use was deleted. The files prepared for the last
    /// connection stay in the App Group, so they do not prove that there is one.
    var hasProfile: Bool { profile != nil || customProfile == true }

    /// Traffic recorded on the local day of `date`; nothing once that day is over.
    func usage(on date: Date) -> UInt64? {
        guard let today, today.date == Self.day(of: date) else { return nil }
        return today.bytes
    }

    static func day(of date: Date) -> String {
        let formatter = DateFormatter()
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter.string(from: date)
    }
}

/// Why the tunnel is not or cannot be connected from a widget or the toggle.
enum WidgetProblem: String, Codable, Error {
    /// No profile is in use, or Billow has not prepared one yet.
    case noProfile
    /// The extension sees no VPN configuration, or the system refused access to
    /// it. Only the app creates one, because saving the first one shows the system
    /// permission dialog.
    case notAuthorized
    case resources
    case engine
    case network
    case timeout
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

    /// The reason for an error a start threw.
    init(startError error: Error) {
        if let known = error as? WidgetProblem {
            self = known
        } else if error is CancellationError {
            // The system ends an intent that takes too long.
            self = .timeout
        } else {
            self = BillowSurfaces.isPermissionError(error) ? .notAuthorized : .failed
        }
    }
}

/// The last start from a widget or the toggle that failed:
/// `<App Group>/widget-failure/<edition>.json`. The tunnel cannot report a start
/// that never reached it, that timed out or that crashed it. Holds the kind of
/// failure and the time only, because system errors can name servers.
struct WidgetStartFailure: Codable, Equatable {
    var reason: WidgetProblem
    var at: Date

    static func url(root: URL, edition: String) -> URL {
        root.appendingPathComponent("widget-failure", isDirectory: true).appendingPathComponent("\(edition).json")
    }

    static func read(root: URL, edition: String) -> WidgetStartFailure? {
        guard let data = try? Data(contentsOf: url(root: root, edition: edition)) else { return nil }
        return try? JSONDecoder().decode(WidgetStartFailure.self, from: data)
    }

    func write(root: URL, edition: String) throws {
        let target = Self.url(root: root, edition: edition)
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(),
                                                withIntermediateDirectories: true)
        try JSONEncoder().encode(self).write(to: target, options: .atomic)
    }

    /// Every start makes the previous reason obsolete. The tunnels call this too,
    /// which covers starts from the app, Shortcuts, Settings and On-Demand.
    static func clear(root: URL, edition: String) {
        try? FileManager.default.removeItem(at: url(root: root, edition: edition))
    }
}

/// The part of the tunnel's own `<App Group>/status/<edition>.json` the widgets
/// need. They only read this file.
struct WidgetTunnelRecord: Decodable, Equatable {
    enum End: Equatable {
        /// Stopped on request.
        case stopped
        case failed(WidgetProblem)
    }

    var running: Bool
    var lastError: String?
    var errorCode: Int?
    var startedAt: Date?
    var writtenAt = Date.distantPast

    private enum CodingKeys: String, CodingKey {
        case running, lastError, errorCode, startedAt
    }

    static func read(root: URL, edition: String) -> WidgetTunnelRecord? {
        let url = root.appendingPathComponent("status/\(edition).json")
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        guard let data = try? Data(contentsOf: url),
              var record = try? decoder.decode(WidgetTunnelRecord.self, from: data) else { return nil }
        let attributes = try? FileManager.default.attributesOfItem(atPath: url.path)
        record.writtenAt = attributes?[.modificationDate] as? Date ?? .distantPast
        return record
    }

    var failure: WidgetProblem? { lastError == nil ? nil : WidgetProblem(statusCode: errorCode) }

    /// How the start that began at `date` ended. Nil when the tunnel left no word,
    /// as after a crash; an older record says nothing about this start.
    func end(since date: Date) -> End? {
        guard writtenAt >= date, !running else { return nil }
        return failure.map(End.failed) ?? .stopped
    }

    /// The reason to show while disconnected. A failed start from the widget is the
    /// newer one, unless the tunnel has started since.
    static func reason(tunnel: WidgetTunnelRecord?, start: WidgetStartFailure?) -> WidgetProblem? {
        if let start, (tunnel?.startedAt ?? .distantPast) <= start.at { return start.reason }
        return tunnel?.failure
    }
}
