
// Appended to Shared/BillowSurfaces.swift and run on the Mac by
// verify-host-sources.sh.
let widgetRoot = FileManager.default.temporaryDirectory.appendingPathComponent("billow-widget-" + UUID().uuidString)
defer { try? FileManager.default.removeItem(at: widgetRoot) }

// What src-tauri/src/ios_vpn.rs sends, with a field a newer app might add.
let sent = #"{"profile":"Main","customProfile":false,"mode":"rule","node":"HK-01","today":{"date":"2026-12-31","bytes":7},"todayKnown":true,"quota":{"used":3,"total":10,"expire":1800000000},"updatedAtMs":42,"later":1}"#
var shared = try JSONDecoder().decode(WidgetSharedState.self, from: Data(sent.utf8))
shared.tunnelId = "app.example.rust"
precondition(WidgetSharedState.read(root: widgetRoot, edition: "rust") == nil)
try shared.write(root: widgetRoot, edition: "rust")
precondition(WidgetSharedState.read(root: widgetRoot, edition: "rust") == shared)
precondition(WidgetSharedState.read(root: widgetRoot, edition: "mihomo") == nil, "editions share a file")

let now = Date()
shared.today = .init(date: WidgetSharedState.day(of: now), bytes: 7)
precondition(shared.usage(on: now) == 7)
let tomorrow = Calendar.current.date(byAdding: .day, value: 1, to: now)!
precondition(shared.usage(on: tomorrow) == nil, "yesterday's usage is still shown")
print("ok: widget state is stored per edition and drops usage after midnight")
