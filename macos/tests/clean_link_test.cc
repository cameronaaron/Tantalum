// Tests the link-cleaning rule of copy-links-without-tracking-parameters.patch
// on its own; crates/patchset/tests/clean_link.rs compiles and runs it.
#include <cassert>
#include <cstdio>
#define TANTALUM_CLEAN_LINK_RULE_ONLY
#include "chrome/common/tantalum/clean_link.h"
using tantalum::CleanQuery;
int main() {
  assert(CleanQuery("") == "");
  assert(CleanQuery("utm_source=x&utm_medium=y") == "");
  assert(CleanQuery("id=7&utm_campaign=z&page=2") == "id=7&page=2");
  assert(CleanQuery("q=a&fbclid=abc") == "q=a");
  assert(CleanQuery("gclid=1&v=dQw4w9WgXcQ&t=42") == "v=dQw4w9WgXcQ&t=42");
  assert(CleanQuery("ref=home&source=nav&si=abc") == "ref=home&source=nav&si=abc");
  assert(CleanQuery("utm=keep&utmx=keep") == "utm=keep&utmx=keep");
  assert(CleanQuery("a&&b=&fbclid&c=3") == "a&b=&c=3");
  assert(CleanQuery("x=1&_gl=1*abc&gbraid=2") == "x=1");
  std::puts("clean_link: all checks passed");
}
