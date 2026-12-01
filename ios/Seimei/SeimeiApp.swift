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

/// Injects the active seimei `Tokens` into the environment and switches between pairing, lock, and the native app.
struct RootView: View {
    @Bindable var model: Model
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let t = model.theme.tokens(for: colorScheme)
        ZStack {
            t.surface.ignoresSafeArea()
            phaseContent
        }
        .environment(\.tokens, t)
        .tint(t.primary)
        .animation(Motion.spring, value: model.phase)
        .animation(.easeInOut(duration: 0.22), value: model.themeId)
        .onChange(of: scenePhase, initial: true) { _, phase in
            model.scene(phase)
        }
        .alert(model.notice ?? "", isPresented: $model.noticeShown) {
            Button("OK", role: .cancel) {}
        }
    }

    @ViewBuilder
    private var phaseContent: some View {
        switch model.phase {
        case .unpaired:
            NavigationStack {
                PairView(model: model)
            }
            .transition(.opacity)
        case .locked:
            LockView(model: model)
                .transition(.opacity)
        case .open:
            MainView(model: model)
                .transition(.opacity)
        }
    }
}
