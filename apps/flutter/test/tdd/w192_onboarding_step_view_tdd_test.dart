// SPDX-License-Identifier: MIT

// Hermetic coverage for OnboardingStepView._render (W192 tail, lines 627-735):
// every control variant of the switch — text field, choice (plain field and
// the experienceArchetype special case), toggle, and info section — writing
// straight into a mutable OnboardingDraft. All copy is distinctive literals
// owned by this file, so a rendering regression fails loudly.

import 'package:flutter_test/flutter_test.dart';
// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/onboarding/draft_store.dart';
import 'package:anima_control/features/onboarding/step_defs.dart';
import 'package:anima_control/features/onboarding/steps/onboarding_step_view.dart';

OnboardingStepSpec _spec(List<OnboardingControl> controls) {
  return OnboardingStepSpec(
    id: OnboardingStepId.profile,
    title: 'W192 Step Title',
    description: 'W192 step description',
    greeting: 'W192 companion greeting',
    controls: controls,
  );
}

Future<void> _pump(
  WidgetTester tester,
  OnboardingStepSpec spec,
  OnboardingDraft draft,
  List<int> nextCount,
) async {
  // The step scrolls; enlarge the surface so every control is tappable.
  tester.view.physicalSize = const Size(900, 3000);
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: OnboardingStepView(
          spec: spec,
          draft: draft,
          onNext: () => nextCount[0]++,
        ),
      ),
    ),
  );
  await tester.pump();
}

bool _choiceSelected(WidgetTester tester, String label) {
  return tester
      .widget<ChoiceChip>(
        find.ancestor(of: find.text(label), matching: find.byType(ChoiceChip)),
      )
      .selected;
}

bool _switchValue(WidgetTester tester) {
  return tester.widget<Switch>(find.byType(Switch)).value;
}

void main() {
  testWidgets('text field shows label/placeholder/help and writes draft',
      (tester) async {
    final draft = OnboardingDraft(<String, dynamic>{'userName': 'Ada'});
    final next = <int>[0];
    await _pump(
      tester,
      _spec(<OnboardingControl>[
        const OnboardingTextFieldControl(
          label: 'W192 Name Label',
          field: 'userName',
          placeholder: 'W192 name hint',
          help: 'W192 name help',
        ),
      ]),
      draft,
      next,
    );

    expect(find.text('W192 Step Title'), findsOneWidget);
    expect(find.text('W192 companion greeting'), findsOneWidget);
    expect(find.text('W192 Name Label'), findsOneWidget);
    expect(find.text('W192 name help'), findsOneWidget);
    // Pre-seeded draft value is the field's initial value.
    final field = tester.widget<TextFormField>(find.byType(TextFormField));
    expect(field.initialValue, 'Ada');

    await tester.enterText(find.byType(TextFormField), 'Grace');
    await tester.pump();
    expect(draft['userName'], 'Grace');
    // Text edits do not advance the wizard.
    expect(next[0], 0);
  });

  testWidgets('text field with non-string draft value starts empty',
      (tester) async {
    final draft = OnboardingDraft(<String, dynamic>{'userName': 42});
    final next = <int>[0];
    await _pump(
      tester,
      _spec(<OnboardingControl>[
        const OnboardingTextFieldControl(
          label: 'W192 Bio Label',
          field: 'userName',
          placeholder: 'W192 bio hint',
          maxLines: 3,
        ),
      ]),
      draft,
      next,
    );

    final field = tester.widget<TextFormField>(find.byType(TextFormField));
    expect(field.initialValue, '');
    // maxLines is forwarded to the inner TextField (TextFormField has no
    // maxLines getter of its own).
    expect(
      tester
          .widget<TextField>(
            find.descendant(
              of: find.byType(TextFormField),
              matching: find.byType(TextField),
            ),
          )
          .maxLines,
      3,
    );
    expect(find.text('W192 bio hint'), findsOneWidget);

    await tester.enterText(find.byType(TextFormField), 'rewritten');
    await tester.pump();
    expect(draft['userName'], 'rewritten');
  });

  testWidgets('choice marks preselected option and tap writes plain field',
      (tester) async {
    final draft = OnboardingDraft(<String, dynamic>{'themeMode': 'light'});
    final next = <int>[0];
    await _pump(
      tester,
      _spec(<OnboardingControl>[
        const OnboardingChoiceControl(
          label: 'W192 Theme Label',
          field: 'themeMode',
          options: <({String value, String label})>[
            (value: 'dark', label: 'W192 Dark'),
            (value: 'light', label: 'W192 Light'),
            (value: 'system', label: 'W192 System'),
          ],
        ),
      ]),
      draft,
      next,
    );

    expect(find.text('W192 Theme Label'), findsOneWidget);
    expect(_choiceSelected(tester, 'W192 Dark'), isFalse);
    expect(_choiceSelected(tester, 'W192 Light'), isTrue);
    expect(_choiceSelected(tester, 'W192 System'), isFalse);

    await tester.tap(find.text('W192 Dark'));
    await tester.pump();
    expect(draft['themeMode'], 'dark');
    // A choice tap advances like the Continue button.
    expect(next[0], 1);
  });

  testWidgets('experienceArchetype choice resets module bundle and vessel',
      (tester) async {
    final draft = OnboardingDraft(<String, dynamic>{
      'experienceArchetype': 'casual',
      'vesselDisplayModelId': 'preset-live2d-2',
      'screenWatcherEnabled': true,
    });
    final next = <int>[0];
    await _pump(
      tester,
      _spec(<OnboardingControl>[
        const OnboardingChoiceControl(
          label: 'W192 Experience Label',
          field: 'experienceArchetype',
          options: <({String value, String label})>[
            (value: 'quiet', label: 'W192 Quiet'),
            (value: 'muse', label: 'W192 Muse'),
          ],
        ),
      ]),
      draft,
      next,
    );

    expect(_choiceSelected(tester, 'W192 Quiet'), isFalse);
    expect(draft.experienceArchetype, 'casual');
    // casual preset enables hearing; selecting quiet must replace it.
    expect(draft.moduleEnabled('hearing'), isTrue);

    await tester.tap(find.text('W192 Quiet'));
    await tester.pump();

    expect(draft['experienceArchetype'], 'quiet');
    expect(draft.experienceArchetype, 'quiet');
    // setExperienceArchetype side effects, not a plain draft[field] write:
    expect(draft.moduleEnabled('hearing'), isFalse);
    expect(draft.moduleEnabled('speech'), isFalse);
    expect(draft.moduleEnabled('memory'), isTrue);
    expect(draft['vesselDisplayModelId'], '');
    expect(draft['screenWatcherEnabled'], isFalse);
    expect(next[0], 1);
  });

  testWidgets('toggle falls back to defaultValue and writes draft on tap',
      (tester) async {
    final draft = OnboardingDraft();
    final next = <int>[0];
    const spec = OnboardingStepSpec(
      id: OnboardingStepId.thinking,
      title: 'W192 Toggle Title',
      description: 'W192 toggle description',
      controls: <OnboardingControl>[
        OnboardingToggleControl(
          label: 'W192 Asides Label',
          field: 'subconsciousAsides',
          description: 'W192 asides description',
          defaultValue: true,
        ),
      ],
    );
    await _pump(tester, spec, draft, next);

    expect(find.text('W192 Asides Label'), findsOneWidget);
    expect(find.text('W192 asides description'), findsOneWidget);
    // No bool in draft yet, so defaultValue (true) drives the switch.
    expect(_switchValue(tester), isTrue);

    await tester.tap(find.byType(Switch));
    await tester.pump();
    expect(draft['subconsciousAsides'], isFalse);
    expect(next[0], 0);

    // Re-pumping the same draft now reflects the stored false.
    await _pump(tester, spec, draft, next);
    expect(_switchValue(tester), isFalse);
  });

  testWidgets('toggle stored bool overrides defaultValue in both directions',
      (tester) async {
    final draft = OnboardingDraft(<String, dynamic>{
      'subconsciousAsides': false,
      'heartbeatsEnabled': true,
    });
    final next = <int>[0];
    await _pump(
      tester,
      _spec(<OnboardingControl>[
        const OnboardingToggleControl(
          label: 'W192 Stored Off',
          field: 'subconsciousAsides',
          defaultValue: true,
        ),
        const OnboardingToggleControl(
          label: 'W192 Stored On',
          field: 'heartbeatsEnabled',
          defaultValue: false,
        ),
      ]),
      draft,
      next,
    );

    final switches = tester.widgetList<Switch>(find.byType(Switch)).toList();
    expect(switches.map((s) => s.value).toList(), <bool>[false, true]);

    await tester.tap(find.byType(Switch).first);
    await tester.pump();
    expect(draft['subconsciousAsides'], isTrue);
    expect(draft['heartbeatsEnabled'], isTrue);
  });

  testWidgets('info control renders title, description and chips',
      (tester) async {
    final draft = OnboardingDraft();
    final next = <int>[0];
    await _pump(
      tester,
      _spec(<OnboardingControl>[
        const OnboardingInfoControl(
          title: 'W192 Info Title',
          description: 'W192 info description',
          chips: <String>['W192 Chip Alpha', 'W192 Chip Beta'],
        ),
        const OnboardingInfoControl(title: 'W192 Bare Title'),
      ]),
      draft,
      next,
    );

    expect(find.text('W192 Info Title'), findsOneWidget);
    expect(find.text('W192 info description'), findsOneWidget);
    expect(find.text('W192 Bare Title'), findsOneWidget);
    expect(find.text('W192 Chip Alpha'), findsOneWidget);
    expect(find.text('W192 Chip Beta'), findsOneWidget);
    expect(find.byType(Chip), findsNWidgets(2));
    // Static info sections never mutate the draft or advance.
    expect(draft['userName'], isNull);
    expect(next[0], 0);
  });

  testWidgets('all control kinds compose in one step and each writes its field',
      (tester) async {
    final draft = OnboardingDraft(<String, dynamic>{'themeMode': 'dark'});
    final next = <int>[0];
    await _pump(
      tester,
      _spec(<OnboardingControl>[
        const OnboardingTextFieldControl(
          label: 'W192 Mixed Name',
          field: 'userName',
        ),
        const OnboardingChoiceControl(
          label: 'W192 Mixed Theme',
          field: 'themeMode',
          options: <({String value, String label})>[
            (value: 'dark', label: 'W192 Mixed Dark'),
            (value: 'light', label: 'W192 Mixed Light'),
          ],
        ),
        const OnboardingToggleControl(
          label: 'W192 Mixed Toggle',
          field: 'mcpWebSearchEnabled',
        ),
        const OnboardingInfoControl(
          title: 'W192 Mixed Info',
          chips: <String>['W192 Mixed Chip'],
        ),
      ]),
      draft,
      next,
    );

    expect(find.text('W192 Mixed Chip'), findsOneWidget);
    // Toggle default is false when neither draft nor defaultValue says true.
    expect(_switchValue(tester), isFalse);

    await tester.enterText(find.byType(TextFormField), 'Lin');
    await tester.pump();
    expect(draft['userName'], 'Lin');

    await tester.tap(find.text('W192 Mixed Light'));
    await tester.pump();
    expect(draft['themeMode'], 'light');
    expect(next[0], 1);

    await tester.tap(find.byType(Switch));
    await tester.pump();
    expect(draft['mcpWebSearchEnabled'], isTrue);
    await _pump(
      tester,
      _spec(<OnboardingControl>[
        const OnboardingToggleControl(
          label: 'W192 Mixed Toggle',
          field: 'mcpWebSearchEnabled',
        ),
      ]),
      draft,
      next,
    );
    expect(_switchValue(tester), isTrue);
  });
}
