import SwiftUI

@main
struct SeimeiApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        WindowGroup {
            RootView(model: Model.shared)
        }
    }
}

/// The screen for the model's phase: pairing, the lock, or the server's page.
struct RootView: View {
    @Bindable var model: Model
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            switch model.phase {
            case .unpaired:
                NavigationStack {
                    PairView(model: model)
                }
            case .locked:
                LockView(model: model)
            case .open:
                WebView(
                    server: model.server, token: model.token ?? "", shown: model.shown, link: model.link,
                    onLoad: model.checkSession
                )
                .ignoresSafeArea()
            }
        }
        .onChange(of: scenePhase, initial: true) { _, phase in
            model.scene(phase)
        }
        .alert(model.notice ?? "", isPresented: $model.noticeShown) {
            Button("OK", role: .cancel) {}
        }
    }
}
