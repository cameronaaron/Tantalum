// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Tests where a tab dragged in the vertical tab strip goes when held over
// another tab. The header is tantalum_tab_contact.h from
// group-tabs-dropped-onto-each-other.patch; crates/patchset/tests/
// tab_contact.rs rebuilds it from the patch and runs this file against it.
//
// The drag is simulated a pixel at a time over three equal tabs, with the
// dragged tab's centre following the pointer. Each step applies one rule and
// re-lays out the tabs, as DraggedTabsContainer does.

#include <cstdio>
#include <string>
#include <vector>

#include "chrome/browser/ui/views/tabs/common/tantalum_tab_contact.h"

namespace {

using tantalum::contact::Zone;
using tantalum::contact::ZoneAt;

int failures = 0;

void Check(bool ok, const std::string& what) {
  if (!ok) {
    ++failures;
    std::fprintf(stderr, "FAILED: %s\n", what.c_str());
  }
}

constexpr char kDragged = 'D';

int IndexOf(const std::string& order, char tab) {
  return static_cast<int>(order.find(tab));
}

// Chromium 159's reorder (DraggedTabsContainer::GetTargetForTabDrag): the
// dragged tab goes before the first tab whose crossover point its centre
// has not reached. Returns the new order.
std::string ChromiumReorder(const std::string& order, int centre, int height) {
  std::string rest;
  for (char c : order) {
    if (c != kDragged) {
      rest += c;
    }
  }
  bool after_dragged = false;
  for (size_t i = 0; i < order.size(); ++i) {
    if (order[i] == kDragged) {
      after_dragged = true;
      continue;
    }
    const int child_centre = static_cast<int>(i) * height + height / 2;
    const int adjusted = after_dragged ? child_centre - height : child_centre;
    if (centre < adjusted + height / 2) {
      std::string out = rest;
      out.insert(out.find(order[i]), 1, kDragged);
      return out;
    }
  }
  return rest + kDragged;
}

struct Run {
  std::string final_order;
  std::vector<char> held;  // The tab held over at each step, or 0.
  bool held_before_passing = false;
};

// Drags the tab at its slot's centre to `to`, a pixel at a time. `old_rule`
// selects the first version: a hold on the pointer's middle half of a tab,
// then Chromium's reorder. Otherwise ZoneAt() decides both.
Run Drag(std::string order, int to, int height, bool old_rule, char watch) {
  Run run;
  int centre = IndexOf(order, kDragged) * height + height / 2;
  const int step = to > centre ? 1 : -1;
  const int start_index = IndexOf(order, kDragged);
  const int watch_index = IndexOf(order, watch);
  bool passed = false;
  for (; centre != to; centre += step) {
    char held = 0;
    bool decided = false;
    for (size_t i = 0; i < order.size() && !decided; ++i) {
      if (order[i] == kDragged) {
        continue;
      }
      const int top = static_cast<int>(i) * height;
      if (old_rule) {
        const int edge = height / tantalum::contact::kEdgeFraction;
        if (centre >= top + edge && centre < top + height - edge) {
          held = order[i];
          decided = true;
        }
        continue;
      }
      const Zone zone = ZoneAt(centre, top, height);
      if (zone == Zone::kOutside) {
        continue;
      }
      decided = true;
      std::string rest = order;
      rest.erase(rest.find(kDragged), 1);
      const size_t at = rest.find(order[i]);
      if (zone == Zone::kHold) {
        held = order[i];
      } else if (zone == Zone::kBefore) {
        order = rest.insert(at, 1, kDragged);
      } else {
        order = rest.insert(at + 1, 1, kDragged);
      }
    }
    if (!decided) {
      order = ChromiumReorder(order, centre, height);
    }
    run.held.push_back(held);
    if (held == watch && !passed) {
      run.held_before_passing = true;
    }
    const bool now_past = (watch_index > start_index)
                              ? IndexOf(order, kDragged) > IndexOf(order, watch)
                              : IndexOf(order, kDragged) < IndexOf(order, watch);
    passed = passed || now_past;
  }
  run.final_order = order;
  return run;
}

bool HeldOver(const Run& run, char tab) {
  for (char c : run.held) {
    if (c == tab) {
      return true;
    }
  }
  return false;
}

}  // namespace

int main() {
  // The rule itself, on a 40-pixel tab at 100.
  Check(ZoneAt(99, 100, 40) == Zone::kOutside, "above the tab is outside");
  Check(ZoneAt(140, 100, 40) == Zone::kOutside, "below the tab is outside");
  Check(ZoneAt(100, 100, 40) == Zone::kBefore, "its top edge is the top quarter");
  Check(ZoneAt(109, 100, 40) == Zone::kBefore, "the top quarter puts it above");
  Check(ZoneAt(110, 100, 40) == Zone::kHold, "the middle half holds");
  Check(ZoneAt(129, 100, 40) == Zone::kHold, "the middle half holds to its end");
  Check(ZoneAt(130, 100, 40) == Zone::kAfter, "the bottom quarter puts it below");
  Check(ZoneAt(120, 100, 0) == Zone::kOutside, "a tab with no height is never held");

  for (int height : {28, 32, 36, 40}) {
    const std::string h = " (tabs " + std::to_string(height) + " high)";
    // Dragging the first tab down over the second, then past it.
    const int down_to = 2 * height + height / 4;  // into the third tab's top
    const Run old_down = Drag("DAB", down_to, height, /*old_rule=*/true, 'A');
    Check(!HeldOver(old_down, 'A'),
          "the first version never holds over the next tab: the reorder moves "
          "it away first" + h);
    const Run down = Drag("DAB", down_to, height, /*old_rule=*/false, 'A');
    Check(down.held_before_passing, "dragging down holds over the next tab" + h);
    Check(down.final_order == "ADB",
          "dragging on past its middle still moves the tab below it, got " +
              down.final_order + h);
    // Dragging the last tab up over the one above it, then past it.
    const int up_to = height - height / 4 - 1;  // into the first tab's bottom
    const Run old_up = Drag("ABD", up_to, height, /*old_rule=*/true, 'B');
    Check(!HeldOver(old_up, 'B'),
          "the first version never holds over the tab above either" + h);
    const Run up = Drag("ABD", up_to, height, /*old_rule=*/false, 'B');
    Check(up.held_before_passing, "dragging up holds over the tab above" + h);
    Check(up.final_order == "ADB",
          "dragging on past its middle still moves the tab above it, got " +
              up.final_order + h);
    // A drag that stops in the middle of the next tab is held there, so the
    // drop groups or splits the two.
    const Run stop = Drag("DAB", height + height / 2, height, false, 'A');
    Check(stop.final_order == "DAB" && !stop.held.empty() &&
              stop.held.back() == 'A',
          "stopping over the middle of the next tab holds it" + h);
  }

  if (failures) {
    std::fprintf(stderr, "%d failure(s)\n", failures);
    return 1;
  }
  std::puts("tab contact: all checks passed");
  return 0;
}
