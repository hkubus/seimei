import SwiftUI

/// Liquid Glass helpers for controls and bars that float over content; messages and screenshots stay solid.
extension View {
    /// A floating control surface: iOS 26 Liquid Glass, or a translucent material with a hairline border on iOS 17-25.
    @ViewBuilder
    func glassSurface(in shape: some Shape, tint: Color? = nil, interactive: Bool = false) -> some View {
        if #available(iOS 26, *) {
            let base = interactive ? Glass.regular.interactive() : Glass.regular
            if let tint {
                glassEffect(base.tint(tint.opacity(0.18)), in: shape)
            } else {
                glassEffect(base, in: shape)
            }
        } else {
            background(.ultraThinMaterial, in: shape)
                .background((tint ?? .clear).opacity(0.12), in: shape)
                .overlay(shape.stroke(Color.white.opacity(0.14), lineWidth: 0.5))
        }
    }

    @ViewBuilder
    func glassButton(prominent: Bool = false) -> some View {
        if #available(iOS 26, *) {
            if prominent { buttonStyle(.glassProminent) } else { buttonStyle(.glass) }
        } else {
            if prominent { buttonStyle(.borderedProminent) } else { buttonStyle(.bordered) }
        }
    }

    /// Floating bar pinned to a scroll edge: content scrolls under it on iOS 26, or sits behind a subtle blur before.
    @ViewBuilder
    func edgeBar<C: View>(_ edge: VerticalEdge, fallback: Color, @ViewBuilder content: () -> C) -> some View {
        let bar = content()
        if #available(iOS 26, *) {
            safeAreaBar(edge: edge) { bar }
        } else {
            safeAreaInset(edge: edge, spacing: 0) {
                bar.background(fallback.opacity(0.92))
            }
        }
    }

    @ViewBuilder
    func glassGroup(spacing: CGFloat? = nil) -> some View {
        if #available(iOS 26, *) {
            GlassEffectContainer(spacing: spacing) { self }
        } else {
            self
        }
    }
}
