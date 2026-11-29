import SeimeiKit
import SwiftUI
import UIKit
import WebKit

/// The server's own page, logged in through its session cookie; other sites open in Safari.
struct WebView: UIViewRepresentable {
    let server: String
    let token: String
    /// False in the background, where the page goes blank.
    let shown: Bool
    /// The page's fragment to open, like "#thread=w1".
    let link: String
    /// After each load of one of the server's pages.
    let onLoad: @MainActor () -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(self)
    }

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        // Nothing of the page outlives this view: a lock ends its session, cookie and all.
        config.websiteDataStore = .nonPersistent()
        config.allowsInlineMediaPlayback = true
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        view.allowsBackForwardNavigationGestures = true
        // The page pads itself for the notch and the home bar (viewport-fit=cover), as a Home Screen web app does.
        view.scrollView.contentInsetAdjustmentBehavior = .never
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) {
        context.coordinator.parent = self
        context.coordinator.update(view)
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKDownloadDelegate {
        var parent: WebView
        /// What the view was last told to show, so an update that changes nothing loads nothing.
        private var page: String?
        /// Where each running download goes.
        private var saving: [WKDownload: URL] = [:]

        init(_ parent: WebView) {
            self.parent = parent
        }

        func update(_ view: WKWebView) {
            let want = parent.shown ? parent.token + " " + parent.link : ""
            guard want != page else { return }
            page = want
            guard parent.shown, let url = URL(string: parent.server + "/" + parent.link) else {
                view.load(URLRequest(url: Coordinator.blank))
                return
            }
            let line = Server.cookie(origin: parent.server, token: parent.token)
            guard let cookie = HTTPCookie.cookies(withResponseHeaderFields: ["Set-Cookie": line], for: url).first else {
                view.load(URLRequest(url: url))
                return
            }
            view.configuration.websiteDataStore.httpCookieStore.setCookie(cookie) { [weak self, weak view] in
                // A newer update may have changed the page while the cookie was being set.
                guard let self, let view, self.page == want else { return }
                view.load(URLRequest(url: url))
            }
        }

        private static let blank = URL(string: "about:blank")!

        private func ours(_ url: URL) -> Bool {
            (try? Server.normalize(url.absoluteString)) == parent.server
        }

        private func external(_ url: URL) {
            if url.scheme == "https" || url.scheme == "http" {
                UIApplication.shared.open(url)
            }
        }

        func webView(
            _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
            decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
        ) {
            guard let url = navigationAction.request.url else {
                decisionHandler(.cancel)
                return
            }
            if url == Coordinator.blank {
                // Each stay in the background leaves this page in the history; a back swipe must not go to it.
                decisionHandler(navigationAction.navigationType == .backForward ? .cancel : .allow)
                return
            }
            if ours(url) && navigationAction.targetFrame != nil {
                decisionHandler(navigationAction.shouldPerformDownload ? .download : .allow)
                return
            }
            if navigationAction.targetFrame == nil && ours(url) {
                // A link that asks for a new window: the app has one, so the page loads in place.
                webView.load(navigationAction.request)
            } else if navigationAction.targetFrame?.isMainFrame ?? true {
                external(url)
            }
            decisionHandler(.cancel)
        }

        func webView(
            _ webView: WKWebView, decidePolicyFor navigationResponse: WKNavigationResponse,
            decisionHandler: @escaping (WKNavigationResponsePolicy) -> Void
        ) {
            let response = navigationResponse.response as? HTTPURLResponse
            let disposition = response?.value(forHTTPHeaderField: "Content-Disposition") ?? ""
            let attachment = disposition.lowercased().hasPrefix("attachment")
            decisionHandler(attachment || !navigationResponse.canShowMIMEType ? .download : .allow)
        }

        func webView(_ webView: WKWebView, navigationAction: WKNavigationAction, didBecome download: WKDownload) {
            download.delegate = self
        }

        func webView(_ webView: WKWebView, navigationResponse: WKNavigationResponse, didBecome download: WKDownload) {
            download.delegate = self
        }

        /// A folder of its own per download, so a name never clashes with an earlier file's.
        func download(
            _ download: WKDownload, decideDestinationUsing response: URLResponse, suggestedFilename: String,
            completionHandler: @escaping (URL?) -> Void
        ) {
            let folder = URL.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            } catch {
                completionHandler(nil)
                return
            }
            let file = folder.appendingPathComponent((suggestedFilename as NSString).lastPathComponent)
            saving[download] = file
            completionHandler(file)
        }

        /// The share sheet offers the file to Files and other apps; the copy here goes once the sheet closes.
        func downloadDidFinish(_ download: WKDownload) {
            guard let file = saving.removeValue(forKey: download) else { return }
            let folder = file.deletingLastPathComponent()
            var top = download.webView?.window?.rootViewController
            while let next = top?.presentedViewController {
                top = next
            }
            guard let top else {
                try? FileManager.default.removeItem(at: folder)
                return
            }
            let share = UIActivityViewController(activityItems: [file], applicationActivities: nil)
            share.popoverPresentationController?.sourceView = download.webView
            share.completionWithItemsHandler = { _, _, _, _ in
                try? FileManager.default.removeItem(at: folder)
            }
            top.present(share, animated: true)
        }

        func download(_ download: WKDownload, didFailWithError error: Error, resumeData: Data?) {
            if let file = saving.removeValue(forKey: download) {
                try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
            }
        }

        func webView(
            _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
            for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures
        ) -> WKWebView? {
            if let url = navigationAction.request.url {
                if ours(url) {
                    webView.load(navigationAction.request)
                } else {
                    external(url)
                }
            }
            return nil
        }

        /// The page's dictation: the microphone for the server's own page, nothing for anyone else.
        func webView(
            _ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin,
            initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType,
            decisionHandler: @escaping (WKPermissionDecision) -> Void
        ) {
            let port = origin.port == 0 ? "" : ":\(origin.port)"
            let from = try? Server.normalize(origin.protocol + "://" + origin.host + port)
            decisionHandler(type == .microphone && from == parent.server ? .grant : .deny)
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            if let url = webView.url, ours(url) {
                parent.onLoad()
            }
        }

        func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
            page = nil
            update(webView)
        }
    }
}
