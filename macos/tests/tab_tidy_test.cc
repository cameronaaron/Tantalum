// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Tests the Tab menu's tidying decisions. The header comes from
// use-tidying-tools-in-the-tab-menu.patch and use-tidying-tools-on-a-timer.patch.
// crates/patchset/tests/tab_tidy.rs rebuilds it from those patches and runs
// this file against it.

#include <algorithm>
#include <cstdio>
#include <string>
#include <utility>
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

Tab T(std::string key) {
  Tab t;
  t.key = std::move(key);
  return t;
}
Tab Pinned(std::string key) {
  Tab t = T(std::move(key));
  t.pinned = true;
  return t;
}
Tab Fixed(std::string key) {
  Tab t = T(std::move(key));
  t.fixed = true;
  return t;
}
Tab Active(std::string key) {
  Tab t = T(std::move(key));
  t.active = true;
  return t;
}
Tab Busy(std::string key) {
  Tab t = T(std::move(key));
  t.busy = true;
  return t;
}

bool IsPermutation(std::vector<size_t> order, size_t n) {
  if (order.size() != n) {
    return false;
  }
  std::sort(order.begin(), order.end());
  for (size_t i = 0; i < n; ++i) {
    if (order[i] != i) {
      return false;
    }
  }
  return true;
}

void TestSort() {
  // Pinned and fixed tabs (groups, split views) keep their places; the runs
  // between them sort separately, so no tab crosses a group.
  const std::vector<Tab> tabs = {Pinned("z.com"), T("c.com"),   T(""),
                                 T("a.com"),      Fixed("m.com"), Fixed("b.com"),
                                 T("b.com"),      T("a.com")};
  const std::vector<size_t> order = tantalum::tidy::SortedOrder(tabs);
  Check(IsPermutation(order, tabs.size()), "sort returns a permutation");
  Check(order[0] == 0, "pinned tab stays first");
  Check(order[4] == 4 && order[5] == 5, "grouped or split tabs stay put");
  Check(order[1] == 3 && order[2] == 1 && order[3] == 2,
        "first run sorted by key, keyless page last");
  Check(order[6] == 7 && order[7] == 6, "second run sorted separately");

  // Stable: equal keys keep their relative order.
  const std::vector<Tab> same = {T("a.com"), T("b.com"), T("a.com")};
  const std::vector<size_t> o2 = tantalum::tidy::SortedOrder(same);
  Check(o2[0] == 0 && o2[1] == 2 && o2[2] == 1, "sort is stable");

  Check(tantalum::tidy::SortedOrder({}).empty(), "empty strip");
}

void TestDuplicates() {
  // The active copy is kept even when it is not the first.
  std::vector<size_t> c = tantalum::tidy::DuplicatesToClose(
      {T("https://a/x"), T("https://b/"), Active("https://a/x"),
       T("https://a/x")});
  Check(c == std::vector<size_t>({0, 3}), "keeps the active copy");

  // Without an active copy, a pinned copy is kept; pinned copies never close.
  c = tantalum::tidy::DuplicatesToClose(
      {T("https://a/"), Pinned("https://a/"), Pinned("https://a/")});
  Check(c == std::vector<size_t>({0}), "keeps pinned copies");

  // Otherwise the first; busy copies (sound, capture, PiP) stay.
  c = tantalum::tidy::DuplicatesToClose(
      {T("https://a/"), Busy("https://a/"), T("https://a/")});
  Check(c == std::vector<size_t>({2}), "keeps the first and busy copies");

  // Pages without an address are never duplicates of each other.
  c = tantalum::tidy::DuplicatesToClose({T(""), T(""), Active("")});
  Check(c.empty(), "keyless pages stay");

  // Never closes every copy.
  c = tantalum::tidy::DuplicatesToClose({T("k"), T("k"), T("k")});
  Check(c.size() == 2, "one copy of each page stays");
}

void TestGroups() {
  const auto groups = tantalum::tidy::SiteGroups(
      {T("b.com"), T("a.com"), Pinned("a.com"), T("b.com"), Fixed("b.com"),
       T("c.com"), T(""), T(""), T("a.com")});
  Check(groups.size() == 2, "one group per site with two loose tabs");
  Check(groups.size() == 2 && groups[0] == std::vector<size_t>({0, 3}),
        "first group is b.com, without its grouped tab");
  Check(groups.size() == 2 && groups[1] == std::vector<size_t>({1, 8}),
        "second group is a.com, without its pinned tab");
}

Tab InGroup(std::string key, std::string group) {
  Tab t = Fixed(std::move(key));
  t.group = std::move(group);
  return t;
}

void TestJoin() {
  using Pairs = std::vector<std::pair<size_t, size_t>>;
  const Pairs j = tantalum::tidy::TabsToJoin(
      {T("a.com"), InGroup("x.com", "a.com"), T("b.com"), Pinned("a.com"),
       InGroup("a.com", "a.com"), T("a.com"), Fixed("a.com"), T(""),
       InGroup("c.com", "")});
  Check(j == Pairs({{0, 1}, {5, 1}}),
        "loose a.com tabs join the first group titled a.com; pinned, "
        "split and keyless tabs stay");
  Check(tantalum::tidy::TabsToJoin({T("a.com"), T("a.com")}).empty(),
        "no group named for the site, nothing to join");
  Check(tantalum::tidy::TabsToJoin({T(""), InGroup("x", "")}).empty(),
        "an untitled group takes no keyless tabs");
}

void TestClear() {
  const std::vector<size_t> c = tantalum::tidy::TabsToClear(
      {Pinned("a"), T("b"), Active("c"), Busy("d"), Fixed("e")});
  Check(c == std::vector<size_t>({1, 2, 4}),
        "closes unpinned tabs, keeps pinned and busy ones");
}

}  // namespace

int main() {
  TestSort();
  TestDuplicates();
  TestGroups();
  TestJoin();
  TestClear();
  if (failures) {
    std::fprintf(stderr, "%d failure(s)\n", failures);
    return 1;
  }
  return 0;
}
