// Tests the Markdown link writer from work-with-page-addresses-and-windows-from-menus.patch.
// crates/patchset/tests/markdown_link.rs compiles and runs it.
#include <cassert>
#include <cstdio>
#include "chrome/common/tantalum/markdown_link.h"
using tantalum::MarkdownLink;
int main() {
  assert(MarkdownLink("Example", "https://example.com/") ==
         "[Example](https://example.com/)");
  // Brackets and backslashes in a title can't end the link text.
  assert(MarkdownLink("a]b[c\\d", "https://e.com/") ==
         "[a\\]b\\[c\\\\d](https://e.com/)");
  assert(MarkdownLink("](javascript:alert(1))", "https://e.com/") ==
         "[\\](javascript:alert(1))](https://e.com/)");
  // Line breaks and runs of spaces become one space; ends are trimmed.
  assert(MarkdownLink("  one\n\n# two\r\tthree  ", "https://e.com/") ==
         "[one # two three](https://e.com/)");
  // Parentheses and spaces in the address can't close the link.
  assert(MarkdownLink("Wiki", "https://en.wikipedia.org/wiki/Rust_(language)") ==
         "[Wiki](https://en.wikipedia.org/wiki/Rust_%28language%29)");
  assert(MarkdownLink("x", "https://e.com/a b\n") == "[x](https://e.com/a%20b)");
  // An empty or blank title uses the address.
  assert(MarkdownLink("", "https://e.com/[x]") ==
         "[https://e.com/\\[x\\]](https://e.com/[x])");
  assert(MarkdownLink(" \n ", "https://e.com/") ==
         "[https://e.com/](https://e.com/)");
  // UTF-8 passes through unchanged.
  assert(MarkdownLink("caf\xc3\xa9 \xe2\x80\x94 menu", "https://e.com/") ==
         "[caf\xc3\xa9 \xe2\x80\x94 menu](https://e.com/)");
  std::puts("markdown_link: all checks passed");
}
