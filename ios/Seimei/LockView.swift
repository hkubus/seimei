import SwiftUI

/// Shown until a login with the device key works; the model starts one each time the app comes on screen.
struct LockView: View {
    let model: Model
    @State private var asking = false

    var body: some View {
        VStack(spacing: 20) {
            Spacer()
            Image(systemName: "lock.fill")
                .font(.system(size: 48))
                .foregroundStyle(.secondary)
            Text("\(model.brand) is locked")
                .font(.title2)
            if let error = model.error {
                Text(error)
                    .foregroundStyle(.red)
                    .multilineTextAlignment(.center)
            }
            Spacer()
            Button {
                model.unlock()
            } label: {
                if model.busy {
                    ProgressView()
                        .frame(maxWidth: .infinity)
                } else {
                    Text(model.faceID ? "Unlock with Face ID" : "Unlock")
                        .frame(maxWidth: .infinity)
                }
            }
            .buttonStyle(.borderedProminent)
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
    }
}
