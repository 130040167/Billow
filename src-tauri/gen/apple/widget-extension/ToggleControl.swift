import AppIntents
import SwiftUI
import WidgetKit

/// Control Center, Lock Screen and Action button toggle.
///
/// We found no reliable public way for a control to open the app only when
/// switching fails. So a failure is explained in the label and, for sizes that show
/// the icon only, in the status text Control Center displays after a change.
@available(iOS 18.0, *)
struct BillowToggleControl: ControlWidget {
    struct Provider: ControlValueProvider {
        var previewValue: BillowEntry { .sample }

        func currentValue() async throws -> BillowEntry { await BillowEntry.current() }
    }

    var body: some ControlWidgetConfiguration {
        StaticControlConfiguration(kind: BillowSurfaces.controlKind, provider: Provider()) { entry in
            ControlWidgetToggle("Billow", isOn: entry.isConnected, action: SetConnectionIntent()) { isOn in
                Label {
                    Text(entry.controlText(isOn: isOn))
                } icon: {
                    Image(systemName: entry.controlSymbol(isOn: isOn))
                }
                .controlWidgetStatus(entry.controlText(isOn: isOn))
            }
        }
        .displayName("Billow")
        .description("Connect or disconnect Billow.")
    }
}

@available(iOS 18.0, *)
extension BillowEntry {
    /// The system also draws the position a tap asks for before the intent has
    /// finished. "Connected" therefore needs a real connection, and a state only
    /// the app can resolve keeps its reason in both positions.
    func controlText(isOn: Bool) -> LocalizedStringResource {
        if case .problem(let problem) = status, !isOn || !canToggle { return problem.localizedStringResource }
        guard isOn else { return "Not Connected" }
        return isConnected ? "Connected" : "Connecting"
    }

    func controlSymbol(isOn: Bool) -> String {
        if case .problem = status, !isOn || !canToggle { return "exclamationmark.shield" }
        return isOn ? "checkmark.shield.fill" : "shield.slash"
    }
}

@available(iOS 18.0, *)
struct SetConnectionIntent: SetValueIntent {
    static let title: LocalizedStringResource = "Connect or Disconnect"
    static let isDiscoverable = false

    @Parameter(title: "Connect")
    var value: Bool

    func perform() async throws -> some IntentResult {
        try await BillowEntry.toggle(connected: value)
        return .result()
    }
}

@available(iOS 16.0, *)
extension WidgetProblem: CustomLocalizedStringResourceConvertible {
    var localizedStringResource: LocalizedStringResource {
        switch self {
        case .noProfile: return "No profile. Open Billow to add one."
        case .notAuthorized: return "The VPN configuration is unavailable. Open Billow to connect."
        case .resources: return "Profile not ready. Open Billow and connect again."
        case .engine: return "The kernel could not start. Open Billow for details."
        case .network: return "The network is unavailable. Open Billow for details."
        case .timeout: return "The connection timed out. Open Billow for details."
        case .failed: return "Connection failed. Open Billow for details."
        case .unreadable: return "Status unavailable. Open Billow to check."
        }
    }
}
