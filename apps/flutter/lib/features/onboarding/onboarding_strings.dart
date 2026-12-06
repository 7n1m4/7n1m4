// SPDX-License-Identifier: GPL-3.0-or-later

/// English copy for the first-run onboarding wizard.
///
/// The generated part mirrors `packages/i18n/src/locales/en/onboarding.yaml`,
/// the shared locale file the Vue reference consumes, so both renderers show
/// the same first-run copy. Flutter has no YAML runtime dependency; the leaves
/// are emitted as getters instead of being parsed at startup.
library;

part 'onboarding_strings.g.dart';
