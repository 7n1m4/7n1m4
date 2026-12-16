// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/onboarding/step_defs.dart';

void main() {
  test('step definitions have unique ids in canonical order', () {
    final ids = onboardingStepDefs.map((step) => step.id).toList();

    expect(ids.length, OnboardingStepId.values.length);
    expect(ids.toSet().length, OnboardingStepId.values.length); // no duplicates
    expect(ids, OnboardingStepId.values);
  });

  test('onboardingStepLabel resolves each step id to its label', () {
    for (final step in onboardingStepDefs) {
      expect(onboardingStepLabel(step), step.label);
    }
  });

  test('onboardingStepSubtitle resolves each step id to its subtitle', () {
    for (final step in onboardingStepDefs) {
      expect(onboardingStepSubtitle(step), step.subtitle);
    }
  });

  test('activeOnboardingSteps drops module-gated steps when module is not true', () {
    final active = activeOnboardingSteps(
      {'hearing': false, 'speech': false},
      hasNoVessel: false,
    );

    expect(
      active.map((step) => step.id).toList(),
      isNot(contains(OnboardingStepId.hearing)),
    );
    expect(
      active.map((step) => step.id).toList(),
      isNot(contains(OnboardingStepId.speech)),
    );
    // non-module-gated steps always show
    expect(active.map((step) => step.id).toList(), contains(OnboardingStepId.welcome));
    expect(active.map((step) => step.id).toList(), contains(OnboardingStepId.finale));
  });

  test('activeOnboardingSteps drops vessel step when hasNoVessel is true', () {
    final active = activeOnboardingSteps({}, hasNoVessel: true);

    expect(active.map((step) => step.id).toList(), isNot(contains(OnboardingStepId.vessel)));
  });
}
