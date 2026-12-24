// Run on macOS after pnpm build with: swift src-tauri/tests/report_webview.swift
import AppKit
import WebKit

final class ReportTest: NSObject, WKURLSchemeHandler, WKScriptMessageHandler, WKNavigationDelegate {
    let dist = URL(fileURLWithPath: FileManager.default.currentDirectoryPath).appendingPathComponent("dist")
    let cases = ["mixed", "legacy", "hundred", "hundred-one", "one-gb", "under-one-gb",
                 "empty", "non-media", "skipped-media", "zero-bytes"]
    var completed = 0
    var web: WKWebView!

    func run() throws {
        let fixture = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("report_ui.js")
        let config = WKWebViewConfiguration()
        // The view stays offscreen for the entire run, including asynchronous dialog events.
        if #available(macOS 14.0, *) { config.preferences.inactiveSchedulingPolicy = .none }
        config.setURLSchemeHandler(self, forURLScheme: "plume-test")
        config.userContentController.add(self, name: "tested")
        config.userContentController.addUserScript(WKUserScript(
            source: try String(contentsOf: fixture, encoding: .utf8), injectionTime: .atDocumentStart, forMainFrameOnly: true))
        web = WKWebView(frame: NSRect(x: 0, y: 0, width: 940, height: 760), configuration: config)
        web.navigationDelegate = self
        next()
    }
    func next() {
        if completed == cases.count { exit(EXIT_SUCCESS) }
        let narrow = ["legacy", "hundred"].contains(cases[completed])
        web.setFrameSize(NSSize(width: narrow ? 680 : 940, height: narrow ? 600 : 760))
        web.load(URLRequest(url: URL(string: "plume-test://localhost/index.html?case=" + cases[completed])!))
    }
    func userContentController(_ controller: WKUserContentController, didReceive msg: WKScriptMessage) {
        guard let result = msg.body as? String, result.hasPrefix("PASS ") else {
            fputs("Report test failed: \(msg.body)\n", stderr)
            exit(EXIT_FAILURE)
        }
        print(result)
        completed += 1
        DispatchQueue.main.async { self.next() }
    }
    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        let url = task.request.url!
        let file = dist.appendingPathComponent(url.path)
        do {
            let data = try Data(contentsOf: file)
            let mime = ["html": "text/html", "js": "application/javascript", "css": "text/css"][file.pathExtension] ?? "application/octet-stream"
            task.didReceive(URLResponse(url: url, mimeType: mime, expectedContentLength: data.count, textEncodingName: "utf-8"))
            task.didReceive(data)
            task.didFinish()
        } catch { task.didFailWithError(error) }
    }
    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
        fputs("\(error)\n", stderr)
        exit(EXIT_FAILURE)
    }
}

NSApplication.shared.setActivationPolicy(.prohibited)
let test = ReportTest()
try test.run()
DispatchQueue.main.asyncAfter(deadline: .now() + 90) {
    fputs("Report WebView timed out\n", stderr)
    exit(EXIT_FAILURE)
}
RunLoop.main.run()
