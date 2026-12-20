// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Tests the order Control-Tab walks, as walk-back-through-recent-tabs-with-control-tab.patch
// creates it. crates/patchset/tests/recent_tabs.rs pulls the header out of the
// patch, builds this file against it and runs it.

#include <cstdint>
#include <cstdio>
#include <vector>

#include "chrome/browser/ui/tantalum_recent_tabs.h"

namespace {

int failures = 0;

void Check(bool ok, const char* what) {
  if (!ok) {
    ++failures;
    std::fprintf(stderr, "FAILED: %s\n", what);
  }
}

using Order = std::vector<size_t>;
using tantalum::recent::RecentOrder;
using tantalum::recent::Step;

void TestOrder() {
  // Tab 2 is active. Last use times: 0 at 50, 1 at 90, 3 at 10, 4 at 90.
  Check(RecentOrder({50, 90, 70, 10, 90}, 2) == Order({2, 1, 4, 0, 3}),
        "active first, then latest use first, ties in tab strip order");
  Check(RecentOrder({5}, 0) == Order({0}), "a single tab is the whole walk");
  Check(RecentOrder({}, 0).empty(), "no tabs, no walk");
  Check(RecentOrder({1, 2}, 7) == Order({1, 0}),
        "an out-of-range active index is left out, not invented");
}

void TestStep() {
  Check(Step(0, false, 4) == 1, "Control-Tab goes one tab further back");
  Check(Step(3, false, 4) == 0, "and wraps to the start");
  Check(Step(0, true, 4) == 3, "Control-Shift-Tab wraps to the end");
  Check(Step(2, true, 4) == 1, "and steps one nearer");
  Check(Step(0, true, 3) == 2,
        "wrapping backwards works for any count, not just powers of two");
  Check(Step(0, false, 1) == 0 && Step(0, true, 1) == 0,
        "one tab: nowhere to go");
  Check(Step(0, false, 0) == 0, "no tabs: no crash");
}

}  // namespace

int main() {
  TestOrder();
  TestStep();
  if (failures) {
    std::fprintf(stderr, "%d failure(s)\n", failures);
    return 1;
  }
  return 0;
}
