// SPDX-License-Identifier: MIT
// W250: setCollapsed (line ~55), closePanel (~62), edge parse top/bottom.
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';

void main() {
  group('setCollapsed', () {
    test('true sets collapsed and leaves edge/panel unchanged', () {
      final s = StageControlStripState(edge: StageStripEdge.left);
      s.togglePanel('chat');
      s.setCollapsed(true);
      expect(s.collapsed, isTrue);
      expect(s.edge, StageStripEdge.left);
      expect(s.openPanel, 'chat');
    });

    test('false clears a collapsed strip', () {
      final s = StageControlStripState(collapsed: true);
      s.setCollapsed(false);
      expect(s.collapsed, isFalse);
    });

    test('repeated same value is idempotent, then toggles back', () {
      final s = StageControlStripState();
      s.setCollapsed(true);
      s.setCollapsed(true);
      expect(s.collapsed, isTrue);
      s.setCollapsed(false);
      s.setCollapsed(false);
      expect(s.collapsed, isFalse);
    });
  });

  group('closePanel', () {
    test('clears an open panel without touching collapsed/edge', () {
      final s = StageControlStripState(edge: StageStripEdge.bottom, collapsed: true);
      s.togglePanel('caption');
      expect(s.openPanel, 'caption');
      s.closePanel();
      expect(s.openPanel, isNull);
      expect(s.collapsed, isTrue);
      expect(s.edge, StageStripEdge.bottom);
    });

    test('already-null openPanel stays null (no throw)', () {
      final s = StageControlStripState();
      expect(s.openPanel, isNull);
      s.closePanel();
      expect(s.openPanel, isNull);
      // Can reopen after close.
      s.togglePanel('mic');
      expect(s.openPanel, 'mic');
      s.closePanel();
      expect(s.openPanel, isNull);
    });
  });

  group("edge parse via fromSettings 'dockedEdge'", () {
    StageStripEdge edgeOf(Object? v) =>
        StageControlStripSettings.fromSettings(<String, dynamic>{'dockedEdge': v}).strip.edge;

    test("'top' parses to StageStripEdge.top exactly", () {
      expect(edgeOf('top'), StageStripEdge.top);
    });

    test("'bottom' parses to StageStripEdge.bottom exactly", () {
      expect(edgeOf('bottom'), StageStripEdge.bottom);
    });

    test("'left' and 'right' still parse exactly", () {
      expect(edgeOf('left'), StageStripEdge.left);
      expect(edgeOf('right'), StageStripEdge.right);
    });

    test('unknown/missing/non-string edge falls back to right', () {
      expect(edgeOf('diagonal'), StageStripEdge.right);
      expect(edgeOf(''), StageStripEdge.right);
      expect(edgeOf('TOP'), StageStripEdge.right);
      expect(edgeOf(null), StageStripEdge.right);
      expect(edgeOf(42), StageStripEdge.right);
      expect(StageControlStripSettings.fromSettings(null).strip.edge, StageStripEdge.right);
      expect(StageControlStripSettings.fromSettings(const <String, dynamic>{}).strip.edge,
          StageStripEdge.right);
    });
  });
}
