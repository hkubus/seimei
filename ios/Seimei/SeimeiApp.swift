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

/// The screen for the model's phase: pairing, the lock, or the native app shell.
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
                MainView(model: model)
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
