import AppIntents
import SwiftUI
import WidgetKit

struct BillowStatusProvider: TimelineProvider {
    func placeholder(in context: Context) -> BillowEntry { .sample }

    func getSnapshot(in context: Context, completion: @escaping (BillowEntry) -> Void) {
        Task { completion(await BillowEntry.current()) }
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<BillowEntry>) -> Void) {
        Task {
            let entry = await BillowEntry.current()
            // The second entry drops today's usage at midnight even when the
            // system delays the next refresh.
            var midnight = entry
            midnight.date = Calendar.current.date(byAdding: .day, value: 1, to: Calendar.current.startOfDay(for: entry.date))
                ?? entry.date.addingTimeInterval(86_400)
            let wait: TimeInterval = entry.status == .link(.connecting) ? 60 : 30 * 60
            completion(Timeline(entries: [entry, midnight], policy: .after(entry.date.addingTimeInterval(wait))))
        }
    }
}

struct BillowStatusWidget: Widget {
    private var families: [WidgetFamily] {
        if #available(iOS 16.0, *) {
            return [.systemSmall, .systemMedium, .accessoryCircular, .accessoryRectangular]
        }
        return [.systemSmall, .systemMedium]
    }

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: BillowSurfaces.widgetKind, provider: BillowStatusProvider()) { entry in
            BillowStatusView(entry: entry).widgetURL(entry.page)
        }
        .configurationDisplayName("Billow")
        .description("Connection status, current node and usage.")
        .supportedFamilies(families)
    }
}

struct BillowStatusView: View {
    @Environment(\.widgetFamily) private var family
    let entry: BillowEntry

    var body: some View {
        if #available(iOS 17.0, *) {
            content.containerBackground(for: .widget) { Color(uiColor: .systemBackground) }
        } else {
            content
        }
    }

    @ViewBuilder private var content: some View {
        if #available(iOS 16.0, *), family == .accessoryCircular {
            ZStack {
                AccessoryWidgetBackground()
                Image(systemName: entry.symbol).font(.title2)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(entry.title))
        } else if #available(iOS 16.0, *), family == .accessoryRectangular {
            VStack(alignment: .leading, spacing: 1) {
                Label(entry.title, systemImage: entry.symbol).font(.headline)
                detail.font(.caption).lineLimit(2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        } else if family == .systemMedium {
            HStack(alignment: .top, spacing: 16) {
                summary
                facts
            }
            .modifier(LegacyPadding())
        } else {
            summary.modifier(LegacyPadding())
        }
    }

    /// The problem when there is one, otherwise the current node.
    @ViewBuilder private var detail: some View {
        if let hint = entry.hint {
            Text(hint)
        } else if let node = entry.node {
            node
        }
    }

    private var summary: some View {
        VStack(alignment: .leading, spacing: 4) {
            Label(entry.title, systemImage: entry.symbol)
                .font(.subheadline.weight(.semibold))
                .foregroundColor(entry.isConnected ? Color.accentColor : Color.primary)
                .lineLimit(2)
                .minimumScaleFactor(0.8)
            detail
                .font(.footnote)
                .foregroundColor(.secondary)
                .lineLimit(2)
            Spacer(minLength: 0)
            action
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    /// iOS 15 and 16 have no interactive widgets: a tap opens Billow.
    @ViewBuilder private var action: some View {
        if #available(iOS 17.0, *), entry.canToggle {
            Button(intent: ToggleFromWidgetIntent(connect: !entry.isConnected)) {
                Text(entry.isConnected ? "Disconnect" : "Connect")
                    .font(.footnote.weight(.semibold))
                    .frame(maxWidth: .infinity)
            }
            .tint(entry.isConnected ? Color.secondary : Color.accentColor)
        }
    }

    private var facts: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let profile = entry.profile { fact("Profile", profile) }
            if let usage = entry.usageText { fact("Today", Text(verbatim: usage)) }
            if let remaining = entry.remaining { fact("Remaining", remaining) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    private func fact(_ name: LocalizedStringKey, _ value: Text) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(name).font(.caption2).foregroundColor(.secondary)
            value.font(.footnote).lineLimit(1)
        }
        .accessibilityElement(children: .combine)
    }
}

/// iOS 17 adds the content margins itself.
private struct LegacyPadding: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 17.0, *) {
            content
        } else {
            content.padding()
        }
    }
}

/// The widget button. Hidden from Shortcuts, where the app's own actions cover it.
@available(iOS 17.0, *)
struct ToggleFromWidgetIntent: AppIntent {
    static let title: LocalizedStringResource = "Connect or Disconnect"
    static let isDiscoverable = false

    @Parameter(title: "Connect")
    var connect: Bool

    init() {}

    init(connect: Bool) {
        self.connect = connect
    }

    func perform() async throws -> some IntentResult {
        try await BillowEntry.toggle(connected: connect)
        return .result()
    }
}
