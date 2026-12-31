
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

// The app shares this once the profile in use was deleted.
precondition(shared.hasProfile)
let deleted = try JSONDecoder().decode(WidgetSharedState.self,
                                       from: Data(#"{"customProfile":false,"todayKnown":true,"updatedAtMs":43}"#.utf8))
precondition(!deleted.hasProfile, "a deleted profile can still be connected")
let customOnly = try JSONDecoder().decode(WidgetSharedState.self, from: Data(#"{"customProfile":true}"#.utf8))
precondition(customOnly.hasProfile, "custom nodes count as a profile")

// A failed start is kept per edition, next to the files of the app and the tunnel.
let secret = NSError(domain: NEVPNErrorDomain, code: NEVPNError.connectionFailed.rawValue,
                     userInfo: [NSLocalizedDescriptionKey: "vpn.example.com refused"])
let failure = WidgetStartFailure(reason: WidgetProblem(startError: secret), at: now)
precondition(WidgetStartFailure.read(root: widgetRoot, edition: "rust") == nil)
try failure.write(root: widgetRoot, edition: "rust")
precondition(WidgetStartFailure.read(root: widgetRoot, edition: "rust") == failure)
precondition(WidgetStartFailure.read(root: widgetRoot, edition: "mihomo") == nil, "editions share a failure")
let failureURL = WidgetStartFailure.url(root: widgetRoot, edition: "rust")
precondition(failureURL != WidgetSharedState.url(root: widgetRoot, edition: "rust"))
let stored = try JSONSerialization.jsonObject(with: Data(contentsOf: failureURL)) as! [String: Any]
precondition(Set(stored.keys) == ["reason", "at"] && stored["reason"] as? String == "failed", "more than the kind is stored")
WidgetStartFailure.clear(root: widgetRoot, edition: "rust")
precondition(WidgetStartFailure.read(root: widgetRoot, edition: "rust") == nil)

// Only a refused configuration is a permission problem.
let refused = NSError(domain: NEVPNErrorDomain, code: NEVPNError.configurationReadWriteFailed.rawValue)
precondition(BillowSurfaces.isPermissionError(refused))
for code in [NEVPNError.configurationInvalid, .configurationDisabled, .connectionFailed, .configurationStale] {
    precondition(!BillowSurfaces.isPermissionError(NSError(domain: NEVPNErrorDomain, code: code.rawValue)))
}
precondition(!BillowSurfaces.isPermissionError(NSError(domain: NSPOSIXErrorDomain, code: refused.code)))
precondition(WidgetProblem(startError: refused) == .notAuthorized)
precondition(WidgetProblem(startError: CancellationError()) == .timeout)
precondition(WidgetProblem(startError: WidgetProblem.timeout) == .timeout, "a timeout is reported as something else")

// The tunnel's record, in the format of ProviderSupport.encodeStatus.
let statusURL = widgetRoot.appendingPathComponent("status/rust.json")
try FileManager.default.createDirectory(at: statusURL.deletingLastPathComponent(), withIntermediateDirectories: true)
func tunnelRecord(_ json: String, writtenAt: Date) throws -> WidgetTunnelRecord {
    try Data(json.utf8).write(to: statusURL, options: .atomic)
    try FileManager.default.setAttributes([.modificationDate: writtenAt], ofItemAtPath: statusURL.path)
    return WidgetTunnelRecord.read(root: widgetRoot, edition: "rust")!
}
let early = ISO8601DateFormatter().string(from: now.addingTimeInterval(-60))
let late = ISO8601DateFormatter().string(from: now.addingTimeInterval(60))
let begin = now.addingTimeInterval(-20)

let kernel = try tunnelRecord(#"{"engine":"rust","running":false,"lastError":"dial vpn.example.com","errorCode":2}"#, writtenAt: now)
precondition(kernel.end(since: begin) == .failed(.engine))
precondition(kernel.end(since: now.addingTimeInterval(5)) == nil, "an earlier failure explains a later start")
precondition(WidgetTunnelRecord.reason(tunnel: kernel, start: nil) == .engine)

let onRequest = try tunnelRecord(#"{"engine":"rust","running":false,"startedAt":"\#(early)"}"#, writtenAt: now)
precondition(onRequest.end(since: begin) == .stopped, "a stop on request is reported as a failure")
precondition(WidgetTunnelRecord.reason(tunnel: onRequest, start: nil) == nil)
// The stop after a timeout writes the same record, and the reason survives it.
let timedOut = WidgetStartFailure(reason: .timeout, at: now)
precondition(WidgetTunnelRecord.reason(tunnel: onRequest, start: timedOut) == .timeout)
precondition(WidgetTunnelRecord.reason(tunnel: nil, start: timedOut) == .timeout)
precondition(WidgetTunnelRecord.reason(tunnel: kernel, start: timedOut) == .timeout)

// The kernel finished starting after the timeout, and only then the stop got through.
let startedLate = try tunnelRecord(#"{"engine":"rust","running":false,"startedAt":"\#(late)"}"#, writtenAt: now)
precondition(WidgetTunnelRecord.reason(tunnel: startedLate, start: timedOut) == .timeout, "a slow start loses the timeout")

// Every start removes the old reason, so a connection that ended later shows none.
let reconnected = try tunnelRecord(#"{"engine":"rust","running":true,"startedAt":"\#(late)"}"#, writtenAt: now)
precondition(reconnected.end(since: begin) == nil, "a crash after the start is taken for a stop on request")
try timedOut.write(root: widgetRoot, edition: "rust")
WidgetStartFailure.clear(root: widgetRoot, edition: "rust")
let ended = try tunnelRecord(#"{"engine":"rust","running":false,"startedAt":"\#(late)"}"#, writtenAt: now)
let cleared = WidgetStartFailure.read(root: widgetRoot, edition: "rust")
precondition(WidgetTunnelRecord.reason(tunnel: ended, start: cleared) == nil, "the old reason is still shown")
print("ok: widget state and start failures are stored per edition and expire")
