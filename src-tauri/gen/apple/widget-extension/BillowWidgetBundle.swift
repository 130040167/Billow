import SwiftUI
import WidgetKit

/// Controls exist from iOS 18, while the extension still installs on iOS 15, so
/// the bundle is chosen at launch.
@main
enum BillowWidgetMain {
    @MainActor static func main() {
        if #available(iOS 18.0, *) {
            BillowWidgetsWithControl.main()
        } else {
            BillowWidgets.main()
        }
    }
}

struct BillowWidgets: WidgetBundle {
    var body: some Widget {
        BillowStatusWidget()
    }
}

@available(iOS 18.0, *)
struct BillowWidgetsWithControl: WidgetBundle {
    var body: some Widget {
        BillowStatusWidget()
        BillowToggleControl()
    }
}
