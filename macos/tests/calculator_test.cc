// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Tests the omnibox calculator header that add-local-calculator-answers.patch
// creates. crates/patchset/tests/calculator.rs pulls the header out of the
// patch, builds this file against it and runs it.

#include <cstdio>
#include <optional>
#include <string>
#include <string_view>

#include "components/omnibox/browser/tantalum_calculator.h"

namespace {

int failures = 0;

void Expect(std::string_view input, std::optional<std::string> want) {
  const std::optional<std::string> got =
      tantalum::calculator::Evaluate(input);
  if (got != want) {
    ++failures;
    std::fprintf(stderr, "Evaluate(\"%.*s\") = %s, want %s\n",
                 static_cast<int>(input.size()), input.data(),
                 got ? got->c_str() : "(none)",
                 want ? want->c_str() : "(none)");
  }
}

void Answers(std::string_view input, const char* want) {
  Expect(input, std::string(want));
}

void Refuses(std::string_view input) {
  Expect(input, std::nullopt);
}

}  // namespace

int main() {
  // Sums, with precedence and associativity.
  Answers("2+2", "4");
  Answers(" 2 + 2 ", "4");
  Answers("1+2*3", "7");
  Answers("(1+2)*3", "9");
  Answers("10-4-3", "3");
  Answers("100/10/5", "2");
  Answers("2^3^2", "512");
  Answers("-2^2", "-4");
  Answers("(-2)^2", "4");
  Answers("2*-3", "-6");
  Answers("7\xC3\x97" "6", "42");
  Answers("9\xC3\xB7" "3", "3");
  Answers("1/3", "0.333333333333");
  Answers("0.1+0.2", "0.3");
  Answers(".5*4", "2");
  Answers("1-1", "0");
  Answers("-1*0", "0");
  Answers("10^21+0", "1e+21");

  // Not sums: a bare number, text, incomplete or malformed input.
  Refuses("");
  Refuses("42");
  Refuses("-42");
  Refuses("(42)");
  Refuses("2+");
  Refuses("+");
  Refuses("(1+2");
  Refuses("1+2)");
  Refuses("2 3");
  Refuses("1.2.3+1");
  Refuses("192.168.1.1");
  Refuses("example.com");
  Refuses("2+2 apples");
  Refuses("1e5+1");
  Refuses("2024-01-05");
  Refuses("007+1");

  // Answers that aren't finite numbers.
  Refuses("1/0");
  Refuses("0/0");
  Refuses("10^400+1");

  // Hostile input: past the length cap, and nesting past the depth cap,
  // must be refused without exhausting the stack.
  Refuses(std::string(1000, '(') + "1+1" + std::string(1000, ')'));
  Refuses(std::string(150, '-') + "1+1");
  const std::string deep_but_allowed =
      std::string(20, '(') + "1+1" + std::string(20, ')');
  Answers(deep_but_allowed, "2");
  const std::string too_deep =
      std::string(40, '(') + "1+1" + std::string(40, ')');
  Refuses(too_deep);
  Refuses(std::string(201, '1'));

  if (failures != 0) {
    std::fprintf(stderr, "%d failure(s)\n", failures);
    return 1;
  }
  return 0;
}
