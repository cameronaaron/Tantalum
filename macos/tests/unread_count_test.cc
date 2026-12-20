// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Tests the pinned-tab unread count header that show-unread-counts-on-pinned-tabs.patch
// creates. crates/patchset/tests/unread_count.rs pulls the header out of the
// patch, builds this file against it and runs it.

#include <cstdio>
#include <string>
#include <string_view>

#include "chrome/browser/ui/views/tabs/tab/tantalum_unread_count.h"

namespace {

int failures = 0;

void Expect(std::u16string_view title, int want) {
  const int got = tantalum::unread::CountFromTitle(title);
  if (got != want) {
    ++failures;
    std::string narrow;
    for (const char16_t c : title) {
      narrow.push_back(c < 0x80 ? static_cast<char>(c) : '?');
    }
    std::fprintf(stderr, "CountFromTitle(\"%s\") = %d, want %d\n",
                 narrow.c_str(), got, want);
  }
}

void ExpectBadge(int count, std::u16string_view want) {
  if (tantalum::unread::BadgeText(count) != want) {
    ++failures;
    std::fprintf(stderr, "BadgeText(%d) is wrong\n", count);
  }
}

}  // namespace

int main() {
  // Sites that show a count.
  Expect(u"(3) Messenger", 3);
  Expect(u"[12] Chat", 12);
  Expect(u"(1) X", 1);
  Expect(u"(7)", 7);
  Expect(u"(99+) Notifications", 99);
  Expect(u"Inbox (12) - someone@example.com - Mail", 12);
  Expect(u"Inbox (4)", 4);
  Expect(u"Primary inbox (2) - Mail", 2);

  // Sites that show no count.
  Expect(u"", 0);
  Expect(u"Messenger", 0);
  Expect(u"(0) Messenger", 0);
  Expect(u"Top 10 (2024) films", 0);
  Expect(u"Results for (3) things - Search", 0);
  Expect(u"Inbox (12)x", 0);
  Expect(u"Inbox (12) more", 0);
  Expect(u"(3)Messenger", 0);
  Expect(u"(3 Messenger", 0);
  Expect(u"(abc) Messenger", 0);
  Expect(u"() Messenger", 0);
  Expect(u"(123456) Too many digits", 0);
  Expect(u"(3] Mismatched", 0);
  Expect(u" (3) Leading space", 0);
  Expect(u"A very long title that goes on (3) - Mail", 0);
  Expect(u"Re: (3) - Mail", 0);
  Expect(u"Inbox (", 0);
  Expect(u"Inbox (9", 0);
  Expect(u"(", 0);
  Expect(u"[", 0);

  ExpectBadge(0, u"");
  ExpectBadge(-4, u"");
  ExpectBadge(1, u"1");
  ExpectBadge(9, u"9");
  ExpectBadge(10, u"10");
  ExpectBadge(99, u"99");
  ExpectBadge(100, u"99+");
  ExpectBadge(99999, u"99+");

  if (failures) {
    std::fprintf(stderr, "%d failures\n", failures);
    return 1;
  }
  return 0;
}
