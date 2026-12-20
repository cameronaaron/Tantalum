// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Usage:
//   swift image_probe.swift bbox <png> <rrggbb>
//     prints "width height left top right bottom" of the image and of the
//     smallest box around every pixel within 6 of that colour on each
//     channel, then "corners N" with how many of that box's four corner
//     pixels have the colour (0 when the box's corners are rounded off).
//   swift image_probe.swift pixel <png> <x> <y>...
//     prints each pixel as rrggbb, one per line.
// For checks of native window geometry from a window shot.
import AppKit
import Foundation

func fail(_ message: String) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(1)
}

let args = Array(CommandLine.arguments.dropFirst())
guard args.count >= 2, let image = NSImage(contentsOfFile: args[1]),
      let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil)
else { fail("usage: image_probe.swift bbox <png> <rrggbb> | pixel <png> <x> <y>...") }

let width = cg.width
let height = cg.height
// Redraw into a known RGBA layout so pixels can be read directly.
var data = [UInt8](repeating: 0, count: width * height * 4)
let drawn: Bool = data.withUnsafeMutableBytes { buffer in
    guard let context = CGContext(
        data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
        bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { return false }
    context.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))
    return true
}
guard drawn else { fail("cannot draw \(args[1])") }

func rgb(_ x: Int, _ y: Int) -> (Int, Int, Int) {
    let i = (y * width + x) * 4
    return (Int(data[i]), Int(data[i + 1]), Int(data[i + 2]))
}

switch args[0] {
case "bbox":
    guard args.count == 3, let hex = Int(args[2], radix: 16) else { fail("bbox <png> <rrggbb>") }
    let want = ((hex >> 16) & 0xff, (hex >> 8) & 0xff, hex & 0xff)
    func matches(_ x: Int, _ y: Int) -> Bool {
        let p = rgb(x, y)
        return abs(p.0 - want.0) <= 6 && abs(p.1 - want.1) <= 6 && abs(p.2 - want.2) <= 6
    }
    var left = width, top = height, right = -1, bottom = -1
    for y in 0..<height {
        for x in 0..<width where matches(x, y) {
            left = min(left, x)
            right = max(right, x)
            top = min(top, y)
            bottom = max(bottom, y)
        }
    }
    guard right >= 0 else { fail("no pixel of \(args[2])") }
    print("\(width) \(height) \(left) \(top) \(right) \(bottom)")
    let corners = [(left, top), (right, top), (left, bottom), (right, bottom)].filter { matches($0.0, $0.1) }
    print("corners \(corners.count)")
case "pixel":
    var rest = Array(args.dropFirst(2))
    while rest.count >= 2 {
        guard let x = Int(rest[0]), let y = Int(rest[1]), x >= 0, y >= 0, x < width, y < height else {
            fail("pixel out of range")
        }
        let p = rgb(x, y)
        print(String(format: "%02x%02x%02x", p.0, p.1, p.2))
        rest.removeFirst(2)
    }
default:
    fail("unknown command \(args[0])")
}
