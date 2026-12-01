import SwiftUI

/// Shown until a login with the device key works; the model starts one each time the app comes on screen.
struct LockView: View {
    let model: Model
    @Environment(\.tokens) private var t
    @State private var asking = false

    var body: some View {
        VStack(spacing: 20) {
            Spacer()
            Image(systemName: "lock.fill")
                .font(.system(size: 48))
                .foregroundStyle(t.text3)
            Text("\(model.brand) is locked")
                .font(.title2.weight(.semibold))
                .foregroundStyle(t.text)
            if let error = model.error {
                Text(error)
                    .foregroundStyle(t.error)
                    .multilineTextAlignment(.center)
                    .transition(.opacity)
            }
            Spacer()
            Button {
                model.unlock()
            } label: {
                if model.busy {
                    ProgressView()
                        .tint(t.onPrimary)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 4)
                } else {
                    Text(model.faceID ? "Unlock with Face ID" : "Unlock")
                        .font(.system(size: 16, weight: .semibold))
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 4)
                }
            }
            .buttonStyle(.borderedProminent)
            .tint(t.primary)
            .controlSize(.large)
            .disabled(model.busy)
            Button("Unpair", role: .destructive) {
                asking = true
            }
            .disabled(model.busy)
            .confirmationDialog("Unpair this iPhone?", isPresented: $asking, titleVisibility: .visible) {
                Button("Unpair", role: .destructive) {
                    model.unpair()
                }
            } message: {
                Text("It forgets the server and its key. Pairing again needs a new code.")
            }
        }
        .padding()
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(t.surface.ignoresSafeArea())
        .animation(Motion.snappy, value: model.busy)
        .animation(Motion.snappy, value: model.error)
    }
}
