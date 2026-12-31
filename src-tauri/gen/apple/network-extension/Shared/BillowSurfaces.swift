import Foundation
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
