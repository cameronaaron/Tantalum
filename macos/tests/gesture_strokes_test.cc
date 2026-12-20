// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Tests how a right-button drag becomes a gesture, as
// run-commands-with-mouse-gestures.patch creates it.
// crates/patchset/tests/gesture_strokes.rs pulls the header out of the
// patch, builds this file against it and runs it.

#include <cstdio>
#include <utility>
#include <vector>

#include "chrome/browser/ui/tabs/tantalum_gesture_strokes.h"

namespace {

int failures = 0;

void Check(bool ok, const char* what) {
  if (!ok) {
    ++failures;
    std::fprintf(stderr, "FAILED: %s\n", what);
  }
}

using tantalum::gestures::Gesture;
using tantalum::gestures::StrokeTracker;
using Path = std::vector<std::pair<float, float>>;

StrokeTracker Drag(const Path& path) {
  StrokeTracker tracker;
  tracker.Start(path[0].first, path[0].second);
  for (size_t i = 1; i < path.size(); ++i) {
    tracker.Move(path[i].first, path[i].second);
  }
  return tracker;
}

void TestGestures() {
  Check(Drag({{400, 300}, {360, 300}, {320, 300}}).Result() == Gesture::kBack,
        "a drag to the left goes back");
  Check(Drag({{0, 0}, {80, 5}}).Result() == Gesture::kForward,
        "a drag to the right goes forward, a little wobble allowed");
  Check(Drag({{0, 0}, {0, -40}, {0, 10}}).Result() == Gesture::kReload,
        "up then down reloads");
  Check(Drag({{0, 0}, {0, 40}, {40, 40}}).Result() == Gesture::kCloseTab,
        "down then right closes the tab");
  Check(Drag({{0, 0}, {0, 100}}).Result() == Gesture::kNewTab,
        "down opens a new tab");
  Check(Drag({{0, 0}, {0, -60}}).Result() == Gesture::kNone,
        "up alone is no gesture");
}

void TestStrokes() {
  StrokeTracker still = Drag({{10, 10}, {25, 20}, {39, 39}});
  Check(!still.Moved() && still.Result() == Gesture::kNone,
        "under the stroke length is a click, not a drag");
  Check(Drag({{0, 0}, {-40, 0}, {-80, 0}, {-120, 0}}).strokes() == "L",
        "a long drag one way is one stroke");
  Check(Drag({{0, 0}, {40, 0}, {40, 40}, {0, 40}, {0, 0}}).strokes() == "RDLU",
        "each turn starts a stroke");
  StrokeTracker scribble =
      Drag({{0, 0}, {-40, 0}, {-40, 40}, {0, 40}, {0, 0}, {-40, 0}});
  Check(scribble.Moved() && scribble.Result() == Gesture::kNone,
        "a scribble is no gesture, even if it starts as one");
  StrokeTracker again = scribble;
  again.Start(0, 0);
  again.Move(-40, 0);
  Check(again.Result() == Gesture::kBack, "a new drag starts clean");
}

}  // namespace

int main() {
  TestGestures();
  TestStrokes();
  return failures == 0 ? 0 : 1;
}
