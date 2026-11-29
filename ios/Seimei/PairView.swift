import SwiftUI
import UIKit

/// The first screen: the server's address and a pairing code from its page.
struct PairView: View {
    let model: Model
    @State private var server = ""
    @State private var code = ""
    @State private var name = ""
    @State private var faceID = true

    var body: some View {
        Form {
            Section {
                TextField("seimei.example.org", text: $server)
                    .keyboardType(.URL)
                    .textContentType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
            } header: {
                Text("Server")
            }
            Section {
                TextField("ABCD-EFGH", text: $code)
                    .textInputAutocapitalization(.characters)
                    .autocorrectionDisabled()
            } header: {
                Text("Pairing code")
            } footer: {
                Text("On the seimei page: Settings, Phone app, Pair a phone")
            }
            Section {
                TextField("iPhone", text: $name)
                    .autocorrectionDisabled()
            } header: {
                Text("Name on the server")
            }
            Section {
                Toggle("Unlock with Face ID", isOn: $faceID)
            } footer: {
                Text("The key that logs this iPhone in then works only after Face ID.")
            }
            if let error = model.error {
                Section {
                    Text(error)
                        .foregroundStyle(.red)
                }
            }
            Section {
                Button {
                    model.pair(server: server, code: code, name: name, faceID: faceID)
                } label: {
                    if model.busy {
                        ProgressView()
                    } else {
                        Text("Pair")
                    }
                }
                .disabled(model.busy)
            }
        }
        .navigationTitle("Pair with seimei")
        .onAppear {
            server = model.server
            name = model.name.isEmpty ? UIDevice.current.name : model.name
            faceID = model.faceID && Model.canFaceID
        }
    }
}
