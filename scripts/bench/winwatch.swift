// 起動から最初のウィンドウが画面に出るまでの時間を計測する。
// 使い方: winwatch <実行ファイル> [引数...]
// 子プロセスを起動し、その PID が持つ layer 0 のウィンドウが画面上に現れた時点で
// "pid=<pid> window_ms=<ms>" を出力して終了する（子プロセスは残す）。
import CoreGraphics
import Foundation

let args = CommandLine.arguments
guard args.count >= 2 else {
    FileHandle.standardError.write("usage: winwatch <exe> [args...]\n".data(using: .utf8)!)
    exit(2)
}

let proc = Process()
proc.executableURL = URL(fileURLWithPath: args[1])
proc.arguments = Array(args.dropFirst(2))
// 環境変数 WINWATCH_STDOUT があれば、子プロセスの標準出力をそのファイルに書く（DIFF_MS などの回収用）
if let outPath = ProcessInfo.processInfo.environment["WINWATCH_STDOUT"] {
    FileManager.default.createFile(atPath: outPath, contents: nil)
    proc.standardOutput = FileHandle(forWritingAtPath: outPath)
} else {
    proc.standardOutput = FileHandle.nullDevice
}
proc.standardError = FileHandle.nullDevice

let start = DispatchTime.now().uptimeNanoseconds
try proc.run()
let pid = proc.processIdentifier

let deadline = start + 30_000_000_000
while DispatchTime.now().uptimeNanoseconds < deadline {
    if let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] {
        for w in list {
            let owner = w[kCGWindowOwnerPID as String] as? Int32
            let layer = w[kCGWindowLayer as String] as? Int
            if owner == pid && layer == 0 {
                let ms = Double(DispatchTime.now().uptimeNanoseconds - start) / 1_000_000
                print("pid=\(pid) window_ms=\(String(format: "%.1f", ms))")
                exit(0)
            }
        }
    }
    usleep(2000)
}
print("pid=\(pid) window_ms=timeout")
exit(1)
