import SwiftUI
import ReplayKit

@main
struct MirroringCompanionApp: App {
    var body: some Scene {
        WindowGroup {
            CompanionHomeView()
        }
    }
}

struct CompanionHomeView: View {
    private let appGroupId = "group.com.mirroring.companion"
    @State private var desktopHost: String = "127.0.0.1"
    @State private var desktopPort: String = "27184"

    var body: some View {
        NavigationView {
            Form {
                Section(header: Text("Desktop Receiver Endpoint")) {
                    TextField("Host IP (127.0.0.1 for USB)", text: $desktopHost)
                        .keyboardType(.URL)
                        .autocapitalization(.none)
                    TextField("Port", text: $desktopPort)
                        .keyboardType(.numberPad)
                    Button("Save Endpoint") {
                        saveEndpoint()
                    }
                }

                Section(
                    header: Text("Start Native 60 FPS Broadcast"),
                    footer: Text("Tap the broadcast icon to stream your iPhone screen in native resolution to Mirroring App.")
                ) {
                    HStack {
                        Spacer()
                        BroadcastPickerRepresentable(extensionBundleId: "com.mirroring.companion.BroadcastExtension")
                            .frame(width: 64, height: 64)
                        Spacer()
                    }
                }
            }
            .navigationTitle("Mirroring Companion")
            .onAppear(perform: loadEndpoint)
        }
    }

    private func loadEndpoint() {
        guard let defaults = UserDefaults(suiteName: appGroupId) else { return }
        if let h = defaults.string(forKey: "desktop_host") {
            desktopHost = h
        }
        let p = defaults.integer(forKey: "desktop_port")
        if p > 0 {
            desktopPort = String(p)
        }
    }

    private func saveEndpoint() {
        guard let defaults = UserDefaults(suiteName: appGroupId) else { return }
        defaults.set(desktopHost, forKey: "desktop_host")
        defaults.set(Int(desktopPort) ?? 27184, forKey: "desktop_port")
    }
}

struct BroadcastPickerRepresentable: UIViewRepresentable {
    let extensionBundleId: String

    func makeUIView(context: Context) -> RPSystemBroadcastPickerView {
        let picker = RPSystemBroadcastPickerView(frame: CGRect(x: 0, y: 0, width: 64, height: 64))
        picker.preferredExtension = extensionBundleId
        picker.showsMicrophoneButton = false
        return picker
    }

    func updateUIView(_ uiView: RPSystemBroadcastPickerView, context: Context) {}
}
