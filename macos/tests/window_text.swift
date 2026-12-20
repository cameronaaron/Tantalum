// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Usage: swift window_text.swift <png-out> <pid>...
// Captures the largest on-screen window of the given processes, without
// raising it, to <png-out>, then prints the text Apple's Vision reads in it,
// one observation per line with where it is. For checks of native UI that a
// page-level test cannot see, such as what the address bar shows.
import AppKit
import CoreGraphics
import Foundation
import Vision

func fail(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(1)
}

let args = Array(CommandLine.arguments.dropFirst())
guard args.count >= 2 else { fail("usage: window_text.swift <png-out> <pid>...") }
let out = args[0]
let pids = Set(args.dropFirst().compactMap { Int($0) })

let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
var bestID = -1
var bestArea = 0.0
for w in list {
    let pid = (w[kCGWindowOwnerPID as String] as? NSNumber)?.intValue ?? -1
    guard pids.contains(pid) else { continue }
    let id = (w[kCGWindowNumber as String] as? NSNumber)?.intValue ?? -1
    let b = w[kCGWindowBounds as String] as? NSDictionary
    let width = (b?["Width"] as? NSNumber)?.doubleValue ?? 0
    let height = (b?["Height"] as? NSNumber)?.doubleValue ?? 0
    if width * height > bestArea {
        bestArea = width * height
        bestID = id
    }
}
guard bestID >= 0 else { fail("no window among \(pids.sorted())") }

let capture = Process()
capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
capture.arguments = ["-x", "-o", "-l\(bestID)", out]
do { try capture.run() } catch { fail("screencapture: \(error)") }
capture.waitUntilExit()
guard capture.terminationStatus == 0 else { fail("screencapture exited \(capture.terminationStatus)") }

guard let image = NSImage(contentsOfFile: out),
      let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil)
else { fail("cannot read \(out)") }
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
// URLs are not words: correction would "fix" them.
request.usesLanguageCorrection = false
do { try VNImageRequestHandler(cgImage: cg, options: [:]).perform([request]) } catch { fail("vision: \(error)") }
// Each line: its box as fractions of the window, measured from the top left
// (left, top, right, bottom), a tab, then the text.
for observation in request.results ?? [] {
    guard let text = observation.topCandidates(1).first?.string else { continue }
    let box = observation.boundingBox
    let edges = [box.minX, 1 - box.maxY, box.maxX, 1 - box.minY].map { String(format: "%.3f", $0) }
    print(edges.joined(separator: " ") + "\t" + text)
}
