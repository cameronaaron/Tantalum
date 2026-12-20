// Copyright 2026 The Tantalum Authors
// Licensed under the Apache License, Version 2.0; see
// http://www.apache.org/licenses/LICENSE-2.0
//
// Tests the gradient-theme colour header that
// paint-profile-gradient-themes.patch creates. crates/patchset/tests/
// gradient_colors.rs pulls the header out of the patch, builds this file
// against it and runs it.

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>

#include "chrome/browser/ui/views/frame/tantalum_gradient_colors.h"

namespace {

using tantalum::gradient::FromArgb;
using tantalum::gradient::Oklab;
using tantalum::gradient::StopsFor;

int failures = 0;

void Check(bool ok, const char* what, uint32_t frame, uint32_t profile) {
  if (!ok) {
    ++failures;
    std::fprintf(stderr, "%s, for frame 0x%08X and profile colour 0x%08X\n",
                 what, frame, profile);
  }
}

double Chroma(const Oklab& c) {
  return std::hypot(c.a, c.b);
}

double HueDegrees(const Oklab& c) {
  return std::atan2(c.b, c.a) * 180 / 3.14159265358979323846;
}

double HueDistance(double a, double b) {
  const double d = std::fmod(std::fabs(a - b), 360);
  return d > 180 ? 360 - d : d;
}

int Spread(uint32_t argb) {
  const int r = (argb >> 16) & 0xFF, g = (argb >> 8) & 0xFF, b = argb & 0xFF;
  return std::max({r, g, b}) - std::min({r, g, b});
}

// A coloured profile colour keeps the frame's lightness in every stop (8-bit
// rounding moves it a little). The middle stop takes the profile colour's hue
// with at least `min_chroma`, and the outer stops turn the hue both ways.
void CheckColoured(uint32_t frame, uint32_t profile, double min_chroma) {
  const auto stops = StopsFor(frame, profile);
  const double l = FromArgb(frame).l;
  for (const uint32_t s : stops) {
    Check((s >> 24) == 0xFF, "every stop is opaque", frame, profile);
    Check(std::fabs(FromArgb(s).l - l) < 0.006,
          "every stop keeps the frame's lightness", frame, profile);
  }
  const Oklab mid = FromArgb(stops[1]);
  Check(Chroma(mid) >= min_chroma, "the gradient is colourful", frame,
        profile);
  const double h = HueDegrees(FromArgb(profile));
  Check(HueDistance(HueDegrees(mid), h) < 4,
        "the middle stop has the profile colour's hue", frame, profile);
  const double before = HueDistance(HueDegrees(FromArgb(stops[0])), h);
  const double after = HueDistance(HueDegrees(FromArgb(stops[2])), h);
  Check(before > 15 && before <= 40, "the first stop turns the hue", frame,
        profile);
  Check(after > 15 && after <= 40, "the last stop turns the hue", frame,
        profile);
  Check(HueDistance(HueDegrees(FromArgb(stops[0])),
                    HueDegrees(FromArgb(stops[2]))) > 30,
        "the outer stops turn opposite ways", frame, profile);
}

// A grey profile colour adds no hue. The middle stop is the frame colour,
// and the outer stops are as neutral as the frame, one step lighter and one
// darker.
void CheckGrey(uint32_t frame, uint32_t profile) {
  const auto stops = StopsFor(frame, profile);
  for (int i = 16; i >= 0; i -= 8) {
    Check(std::abs(static_cast<int>((stops[1] >> i) & 0xFF) -
                   static_cast<int>((frame >> i) & 0xFF)) <= 1,
          "the middle stop is the frame colour", frame, profile);
  }
  for (const uint32_t s : stops) {
    Check((s >> 24) == 0xFF, "every stop is opaque", frame, profile);
    Check(Spread(s) <= Spread(frame) + 2, "a grey's stops stay grey", frame,
          profile);
  }
  const double l = FromArgb(frame).l;
  Check(FromArgb(stops[0]).l >= l && FromArgb(stops[2]).l <= l,
        "a grey's stops step lighter, then darker", frame, profile);
}

}  // namespace

// Covers the Gradient colours and Gradient intensity settings. The spread
// sets how far the outer stops turn the hue, and intensity scales chroma down
// to grey at 0. The defaults give the 35-degree vivid gradient, and
// out-of-range values clamp rather than wrap.
void CheckSpreadAndIntensity(uint32_t frame, uint32_t profile) {
  Check(StopsFor(frame, profile) == StopsFor(frame, profile, 35, 1),
        "the defaults are a 35-degree, full-intensity gradient", frame,
        profile);
  for (const double spread : {90.0, 120.0}) {
    const auto stops = StopsFor(frame, profile, spread, 1);
    const double mid = HueDegrees(FromArgb(stops[1]));
    for (const uint32_t outer : {stops[0], stops[2]}) {
      const double turn = HueDistance(HueDegrees(FromArgb(outer)), mid);
      Check(turn > spread - 15 && turn < spread + 15,
            "the outer stops turn the hue by the chosen spread", frame,
            profile);
    }
  }
  const double vivid = Chroma(FromArgb(StopsFor(frame, profile, 35, 1)[1]));
  const double subtle =
      Chroma(FromArgb(StopsFor(frame, profile, 35, 0.4)[1]));
  Check(subtle < vivid * 0.6, "a subtle gradient has less colour", frame,
        profile);
  for (const uint32_t s : StopsFor(frame, profile, 35, 0)) {
    Check(Spread(s) <= 1, "intensity 0 paints grey", frame, profile);
  }
  Check(StopsFor(frame, profile, 500, 7) == StopsFor(frame, profile, 180, 1),
        "out-of-range settings are clamped", frame, profile);
  Check(StopsFor(frame, profile, -40, -1) == StopsFor(frame, profile, 0, 0),
        "negative settings are clamped to zero", frame, profile);
}

int main() {
  const Oklab white = FromArgb(0xFFFFFFFF);
  Check(std::fabs(white.l - 1) < 1e-4 && Chroma(white) < 1e-4,
        "white is L=1 with no chroma", 0xFFFFFFFF, 0xFFFFFFFF);

  // Dark mode: Chromium's frame is a near-black tone of the profile colour.
  // A gradient taken from that tone alone barely showed, so it must come from
  // the profile colour.
  CheckColoured(0xFF17202E, 0xFF1A73E8, 0.06);  // Blue.
  CheckColoured(0xFF17202E, 0xFF3B4859, 0.04);  // Tantalum's slate default.
  CheckColoured(0xFF2A1B1A, 0xFFD93025, 0.06);  // Red.
  // Light mode: a pale frame.
  CheckColoured(0xFFDDE3EA, 0xFF1A73E8, 0.04);
  CheckColoured(0xFFDCE8DF, 0xFF0B8043, 0.04);  // Green.
  CheckColoured(0x8017202E, 0x801A73E8, 0.06);  // Alpha is ignored.
  CheckGrey(0xFF202124, 0xFF808080);
  CheckGrey(0xFF000000, 0xFF000000);
  CheckGrey(0xFFF1F3F4, 0xFFFFFFFF);
  CheckSpreadAndIntensity(0xFF17202E, 0xFF1A73E8);
  CheckSpreadAndIntensity(0xFFDDE3EA, 0xFFD93025);

  if (failures) {
    std::fprintf(stderr, "%d failures\n", failures);
    return 1;
  }
  return 0;
}
