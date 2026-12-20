// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Tests Tidy Pinned Tabs' decisions. The header is tantalum_tab_tidy.h as
// zip-more-commands-into-the-menus.patch adds it. crates/patchset/tests/
// tidy_pins.rs rebuilds it from the patches and runs this file against it.

#include <cstdio>
#include <string>
#include <vector>

#include "chrome/browser/ui/tantalum_tab_tidy.h"

namespace {

using tantalum::tidy::Tab;

int failures = 0;

void Check(bool ok, const char* what) {
  if (!ok) {
    ++failures;
    std::fprintf(stderr, "FAILED: %s\n", what);
  }
}

Tab Pinned(const std::string& key) {
  Tab tab;
  tab.key = key;
  tab.pinned = true;
  return tab;
}

Tab Loose(const std::string& key) {
  Tab tab;
  tab.key = key;
  return tab;
}

using Indices = std::vector<size_t>;

}  // namespace

int main() {
  using tantalum::tidy::PinnedDuplicatesToClose;
  using tantalum::tidy::PinnedSiteOrder;

  // The later copy of a pinned page closes; the first stays.
  Check(PinnedDuplicatesToClose({Pinned("a"), Pinned("b"), Pinned("a")}) ==
            Indices{2},
        "the second pinned copy closes");
  // The active copy stays, even when it is not the first.
  {
    std::vector<Tab> tabs = {Pinned("a"), Pinned("b"), Pinned("a")};
    tabs[2].active = true;
    Check(PinnedDuplicatesToClose(tabs) == Indices{0},
          "the active copy stays and the first closes");
  }
  // A copy playing sound, captured or in picture-in-picture never closes.
  {
    std::vector<Tab> tabs = {Pinned("a"), Pinned("a")};
    tabs[1].busy = true;
    Check(PinnedDuplicatesToClose(tabs).empty(), "a busy copy stays");
  }
  // Loose tabs are not Tidy Pins' business, even copies of a pinned page.
  Check(PinnedDuplicatesToClose({Pinned("a"), Loose("a"), Loose("a")}).empty(),
        "loose copies stay");
  // Pages without an address (the New Tab page) are never duplicates.
  Check(PinnedDuplicatesToClose({Pinned(""), Pinned("")}).empty(),
        "keyless pinned tabs stay");
  // Three copies: two close.
  Check(PinnedDuplicatesToClose({Pinned("a"), Pinned("a"), Pinned("a")}) ==
            Indices{1, 2},
        "of three copies two close");

  // Pinned tabs of one site follow that site's first tab, and sites keep the
  // order of their first tab. A keyless tab keeps its place; loose tabs are
  // left out.
  Check(PinnedSiteOrder({Pinned("gh"), Pinned("ex"), Pinned("gh"), Pinned(""),
                         Pinned("ex"), Loose("gh")}) ==
            Indices{0, 2, 1, 4, 3},
        "pinned tabs gather by site");
  Check(PinnedSiteOrder({Pinned("a"), Pinned("a"), Pinned("b")}) ==
            Indices{0, 1, 2},
        "tidy pins already in order stay");
  Check(PinnedSiteOrder({Loose("a"), Loose("b")}).empty(),
        "no pinned tabs, nothing to order");

  if (failures != 0) {
    std::fprintf(stderr, "%d failed\n", failures);
    return 1;
  }
  return 0;
}
