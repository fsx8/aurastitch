// Samples one process every 50 ms for align_bench.py: cumulative CPU seconds
// ("C <epoch> <cpu>") and its on-screen windows ("W <epoch> id:WxH,...").
// usage: swiftc -O align_bench_watch.swift -o watch && ./watch <pid> > watch.log

import Foundation
import CoreGraphics
let pid = pid_t(CommandLine.arguments[1])!
var tb = mach_timebase_info_data_t(); mach_timebase_info(&tb)
var last = ""
setvbuf(stdout, nil, _IOLBF, 0)
while true {
  var ri = rusage_info_v4()
  let rc = withUnsafeMutablePointer(to: &ri) { p in
    p.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) } }
  if rc != 0 { break }
  let cpu = Double(ri.ri_user_time + ri.ri_system_time) * Double(tb.numer) / Double(tb.denom) / 1e9
  let now = Date().timeIntervalSince1970
  var wins: [String] = []
  if let l = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] {
    for w in l where (w[kCGWindowOwnerPID as String] as? Int32) == pid {
      let b = w[kCGWindowBounds as String] as! [String: Any]
      wins.append("\(w[kCGWindowNumber as String]!):\(b["Width"]!)x\(b["Height"]!)")
    }
  }
  let ws = wins.sorted().joined(separator: ",")
  if ws != last { print(String(format: "W %.3f %@", now, ws)); last = ws }
  print(String(format: "C %.3f %.4f", now, cpu))
  usleep(50000)
}
