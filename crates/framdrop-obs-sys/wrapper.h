// SPDX-License-Identifier: GPL-2.0-or-later
// Aggregation header fed to bindgen. We bind the public libobs surface needed
// for the M0 spike (startup, video/audio reset, modules, scenes, sources, output).
#include <obs.h>
// Stats dock (#35): process CPU/memory + free-disk helpers live in the util layer,
// not under the obs_ prefix.
#include <util/platform.h>
