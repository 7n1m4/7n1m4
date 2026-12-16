// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/stage/stage_control_strip_state.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';

void main() {
  test('defaults to the right edge, expanded, with stage and caption in catalog order', () {
    final state = StageControlStripState();

    expect(state.edge, StageStripEdge.right);
    expect(state.collapsed, isFalse);
    expect(state.openPanel, isNull);
    expect(state.enabledButtons, <String>{'stage', 'caption'});
    expect(state.activeButtons, <String>['stage', 'caption']);
    expect(state.activeButtons, isNot(equals(['caption', 'stage'])));
    expect(state.isEnabled('stage'), isTrue);
    expect(state.isEnabled('caption'), isTrue);
    expect(state.isEnabled('chat'), isFalse);
  });

  test('activeButtons follows catalog order, not insertion order', () {
    final state = StageControlStripState(enabledButtons: {'mic', 'stage', 'atmosphere', 'caption'});

    expect(state.activeButtons, <String>['stage', 'caption', 'mic', 'atmosphere']);
    expect(state.activeButtons, isNot(equals(state.enabledButtons.toList())));
  });

  test('toggle enables and disables ids and ignores ids outside the catalog', () {
    final state = StageControlStripState();

    state.toggle('chat');
    expect(state.isEnabled('chat'), isTrue);
    expect(state.activeButtons, <String>['stage', 'caption', 'chat']);

    state.toggle('chat');
    expect(state.isEnabled('chat'), isFalse);
    expect(state.activeButtons, <String>['stage', 'caption']);

    state.toggle('atmosphere');
    expect(state.activeButtons, <String>['stage', 'caption', 'atmosphere']);
    state.toggle('atmosphere');
    expect(state.activeButtons, <String>['stage', 'caption']);
    expect(state.enabledButtons, <String>{'stage', 'caption'});

    // An unknown id neither enables nor disables anything and is not stored.
    final before = state.enabledButtons;
    state.toggle('not-a-button');
    expect(state.enabledButtons, before);
    expect(state.activeButtons, <String>['stage', 'caption']);
  });

  test('an empty enable set yields an empty active list without throwing', () {
    final state = StageControlStripState(enabledButtons: <String>{});

    expect(state.activeButtons, isEmpty);
    expect(state.isEnabled('stage'), isFalse);

    state.toggle('mic');
    expect(state.activeButtons, <String>['mic']);
  });

  test('docked edge defaults to right and accepts every edge independently of buttons', () {
    final state = StageControlStripState();

    expect(state.edge, StageStripEdge.right);
    expect(state.activeButtons, <String>['stage', 'caption']);

    state.setEdge(StageStripEdge.left);
    expect(state.edge, StageStripEdge.left);
    expect(state.activeButtons, <String>['stage', 'caption']);

    state.setEdge(StageStripEdge.top);
    expect(state.edge, StageStripEdge.top);
    expect(state.activeButtons, <String>['stage', 'caption']);

    state.setEdge(StageStripEdge.bottom);
    expect(state.edge, StageStripEdge.bottom);
    expect(state.activeButtons, <String>['stage', 'caption']);
  });

  test('collapsed toggles on and off and does not touch the button set', () {
    final state = StageControlStripState();

    expect(state.collapsed, isFalse);
    state.toggleCollapsed();
    expect(state.collapsed, isTrue);
    expect(state.enabledButtons, <String>{'stage', 'caption'});

    state.toggleCollapsed();
    expect(state.collapsed, isFalse);

    state.setCollapsed(true);
    expect(state.collapsed, isTrue);
    expect(state.activeButtons, <String>['stage', 'caption']);

    state.setCollapsed(false);
    expect(state.collapsed, isFalse);
  });

  test('panel toggles open, retarget, and close independently of the button set', () {
    final state = StageControlStripState(enabledButtons: {'stage', 'caption', 'chat'});

    state.togglePanel('stage');
    expect(state.openPanel, 'stage');
    expect(state.activeButtons, <String>['stage', 'caption', 'chat']);

    state.togglePanel('caption');
    expect(state.openPanel, 'caption');

    state.togglePanel('caption');
    expect(state.openPanel, isNull);

    state.togglePanel('stage');
    state.closePanel();
    expect(state.openPanel, isNull);

    // Closing the panel never disables the underlying button.
    expect(state.isEnabled('stage'), isTrue);
  });

  test('reset restores defaults, the right edge, and drops any open panel', () {
    final state = StageControlStripState(
      edge: StageStripEdge.left,
      collapsed: true,
      enabledButtons: {'chat', 'mic'},
    );
    state.togglePanel('chat');

    state.reset();

    expect(state.edge, StageStripEdge.right);
    expect(state.collapsed, isFalse);
    expect(state.openPanel, isNull);
    expect(state.enabledButtons, <String>{'stage', 'caption'});
    expect(state.activeButtons, <String>['stage', 'caption']);
  });

  test('fromSettings reads the daemon camelCase map and falls back per malformed field', () {
    final settings = StageControlStripSettings.fromSettings(<String, dynamic>{
      'dockedEdge': 'left',
      'collapsed': true,
      'backgroundTint': '#123456',
      'captionOpen': false,
      'buttons': <Map<String, dynamic>>[
        <String, dynamic>{'id': 'stage', 'enabled': false},
        <String, dynamic>{'id': 'caption', 'enabled': true},
        <String, dynamic>{'id': 'mic', 'enabled': true},
        <String, dynamic>{'id': 'not-in-catalog', 'enabled': true},
        // An entry with no `enabled` key is not `false`, so it counts on.
        <String, dynamic>{'id': 'actor'},
      ],
    });

    expect(settings.strip.edge, StageStripEdge.left);
    expect(settings.strip.collapsed, isTrue);
    expect(settings.strip.enabledButtons, <String>{'caption', 'mic', 'actor'});
    expect(settings.strip.activeButtons, <String>['caption', 'actor', 'mic']);
    expect(settings.strip.openPanel, isNull);
    expect(settings.backgroundTint, '#123456');
    // captionOpen == false means the caption bar is not open, so docking is
    // the inert none edge rather than the bottom default.
    expect(settings.captionStyle.docking, StageCaptionDocking.none);
    expect(settings.captionStyle.enabled, isTrue);
  });

  test('fromSettings falls back to defaults for missing or malformed sections', () {
    final missing = StageControlStripSettings.fromSettings(null);
    expect(missing.strip.edge, StageStripEdge.right);
    expect(missing.strip.collapsed, isFalse);
    expect(missing.strip.enabledButtons, <String>{'stage', 'caption'});
    expect(missing.backgroundTint, '#171717');
    expect(missing.captionStyle.docking, StageCaptionDocking.bottom);

    final malformed = StageControlStripSettings.fromSettings(<String, dynamic>{
      'dockedEdge': 'diagonal',
      'collapsed': 'yes',
      'backgroundTint': 42,
      'captionOpen': 'no',
      'buttons': 'stage',
    });
    expect(malformed.strip.edge, StageStripEdge.right);
    expect(malformed.strip.collapsed, isFalse);
    expect(malformed.backgroundTint, '#171717');
    expect(malformed.captionStyle.docking, StageCaptionDocking.bottom);
    expect(malformed.strip.enabledButtons, <String>{'stage', 'caption'});

    // Only ids the build surfaces are kept; catalog ids that are not present
    // and an empty result both fall back to the defaults.
    final unknownOnly = StageControlStripSettings.fromSettings(<String, dynamic>{
      'buttons': <Map<String, dynamic>>[
        <String, dynamic>{'id': 'not-in-catalog', 'enabled': true},
      ],
    });
    expect(unknownOnly.strip.enabledButtons, <String>{'stage', 'caption'});

    final allOff = StageControlStripSettings.fromSettings(<String, dynamic>{
      'buttons': <Map<String, dynamic>>[
        <String, dynamic>{'id': 'stage', 'enabled': false},
        <String, dynamic>{'id': 'caption', 'enabled': false},
      ],
    });
    expect(allOff.strip.enabledButtons, <String>{'stage', 'caption'});

    final nonStringEntry = StageControlStripSettings.fromSettings(<String, dynamic>{
      'buttons': <Map<String, dynamic>>[
        <String, dynamic>{'id': 7, 'enabled': true},
        <String, dynamic>{'id': 'actor', 'enabled': true},
      ],
    });
    expect(nonStringEntry.strip.enabledButtons, <String>{'actor'});
  });

  test('state survives a wire round-trip through the settings map', () {
    final original = StageControlStripState(
      edge: StageStripEdge.bottom,
      collapsed: true,
      enabledButtons: {'atmosphere', 'stage'},
    );

    final stored = <String, dynamic>{
      'dockedEdge': switch (original.edge) {
        StageStripEdge.left => 'left',
        StageStripEdge.right => 'right',
        StageStripEdge.top => 'top',
        StageStripEdge.bottom => 'bottom',
      },
      'collapsed': original.collapsed,
      'backgroundTint': '#0b0b0b',
      'buttons': [
        for (final id in kStageStripCatalog)
          <String, dynamic>{'id': id, 'enabled': original.isEnabled(id)},
      ],
    };

    final reparsed = StageControlStripSettings.fromSettings(stored);

    expect(reparsed.strip.edge, original.edge);
    expect(reparsed.strip.collapsed, original.collapsed);
    expect(reparsed.strip.enabledButtons, original.enabledButtons);
    expect(reparsed.strip.activeButtons, original.activeButtons);
    expect(reparsed.backgroundTint, '#0b0b0b');
  });
}