import SwiftUI

@main
struct ClearsignDemoApp: App {
    @State private var tab = 0
    @State private var link: URL?
    @State private var requestID = UUID()

    var body: some Scene {
        WindowGroup {
            TabView(selection: $tab) {
                ReviewExamplesView()
                    .tabItem { Label("Previews", systemImage: "doc.text.magnifyingglass") }
                    .tag(0)
                InspectView(link: link)
                    .id(requestID)
                    .tabItem { Label("Inspect", systemImage: "eye") }
                    .tag(1)
                TransactionInspectorView()
                    .tabItem { Label("Subscriptions", systemImage: "calendar.badge.clock") }
                    .tag(2)
            }
            .onOpenURL { url in
                link = url
                requestID = UUID()
                tab = 1
            }
        }
    }
}
