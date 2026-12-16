// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for the shared status/snackbar/loading/lip-sync
// UI widgets in lib/ui/, across light and dark themes. No daemon, no network, no
// wall-clock waits beyond local pump.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/app_snackbar.dart';
import 'package:anima_control/ui/loading_placeholder.dart';
import 'package:anima_control/ui/lipsync_renderer.dart';
import 'package:anima_control/ui/status_bits.dart';

import '../support/fakes.dart';

const _shapeKey = ValueKey<String>('int109-placeholder-shape');

Widget _app(Widget child, {required Brightness brightness}) => MaterialApp(
      theme: brightness == Brightness.light ? ThemeData.light() : ThemeData.dark(),
      home: Scaffold(body: Center(child: child)),
    );

LipSyncRmsData _frame({
  required double level,
  required int seq,
  String actorId = 'pet',
  int tsMs = 1_700_000_001_000,
}) =>
    LipSyncRmsData(actorId: actorId, level: level, seq: seq, tsMs: tsMs);

void main() {
  group('int60_status_bits_and_snackbar', () {
    // --- ConnectionBadge (status_bits.dart) ---

    testWidgets('badge renders representative states with label + dot colour in light theme',
        (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);

      await tester.pumpWidget(_app(
        ConnectionBadge(client: client),
        brightness: Brightness.light,
      ));

      for (final (state, label, color) in <(DaemonConnectionState, String, Color)>[
        (DaemonConnectionState.connected, 'Connected', Colors.greenAccent),
        (DaemonConnectionState.connecting, 'Connecting', Colors.amberAccent),
        (DaemonConnectionState.failed, 'Failed', Colors.redAccent),
        (DaemonConnectionState.disconnected, 'Disconnected', Colors.grey),
      ]) {
        client.emitStatus(state);
        await tester.pumpAndSettle();
        expect(find.text(label), findsOneWidget, reason: '$state should show "$label"');
        expect(
          tester.widget<Icon>(find.byIcon(Icons.circle)).color,
          color,
          reason: '$state dot should be $color',
        );
      }
    });

    testWidgets('badge authenticating -> reconnecting keeps amber and swaps label',
        (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);

      await tester.pumpWidget(_app(
        ConnectionBadge(client: client),
        brightness: Brightness.light,
      ));
      client.emitStatus(DaemonConnectionState.authenticating);
      await tester.pumpAndSettle();
      expect(find.text('Authenticating'), findsOneWidget);
      expect(tester.widget<Icon>(find.byIcon(Icons.circle)).color, Colors.amberAccent);

      client.emitStatus(DaemonConnectionState.reconnecting);
      await tester.pumpAndSettle();
      expect(find.text('Reconnecting'), findsOneWidget);
      expect(find.text('Authenticating'), findsNothing);
      expect(tester.widget<Icon>(find.byIcon(Icons.circle)).color, Colors.amberAccent);
    });

    testWidgets('badge text follows labelMedium colour in light theme', (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);

      await tester.pumpWidget(_app(
        ConnectionBadge(client: client),
        brightness: Brightness.light,
      ));
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpAndSettle();

      final text = tester.widget<Text>(find.text('Connected'));
      expect(text.style?.color, ThemeData.light().textTheme.labelMedium?.color);
    });

    testWidgets('badge text follows labelMedium colour in dark theme', (tester) async {
      final client = FakeChatClient();
      addTearDown(client.dispose);

      await tester.pumpWidget(_app(
        ConnectionBadge(client: client),
        brightness: Brightness.dark,
      ));
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpAndSettle();

      final text = tester.widget<Text>(find.text('Connected'));
      expect(text.style?.color, ThemeData.dark().textTheme.labelMedium?.color);
    });

    // --- app_snackbar.dart ---

    Widget snackbarSubject(String message) => Builder(
      builder: (context) => ElevatedButton(
        onPressed: () => showAppSnackbar(context, message),
        child: const Text('Show snackbar'),
      ),
    );

    Future<void> tapSnackbar(WidgetTester tester) async {
      await tester.tap(find.text('Show snackbar'));
      await tester.pump();
    }

    testWidgets('snackbar shows message in light theme', (tester) async {
      await tester.pumpWidget(_app(
        snackbarSubject('Settings saved'),
        brightness: Brightness.light,
      ));
      await tapSnackbar(tester);

      expect(find.byType(SnackBar), findsOneWidget);
      expect(find.text('Settings saved'), findsOneWidget);
    });

    testWidgets('snackbar shows message in dark theme', (tester) async {
      await tester.pumpWidget(_app(
        snackbarSubject('Connection failed'),
        brightness: Brightness.dark,
      ));
      await tapSnackbar(tester);

      expect(find.byType(SnackBar), findsOneWidget);
      expect(find.text('Connection failed'), findsOneWidget);
    });

    testWidgets('snackbar replaces prior message on successive calls in both themes',
        (tester) async {
      for (final brightness in <Brightness>[Brightness.light, Brightness.dark]) {
      await tester.pumpWidget(_app(
        snackbarSubject('first message'),
        brightness: brightness,
      ));
      await tapSnackbar(tester);
        await tester.pump(const Duration(milliseconds: 300));
        expect(find.text('first message'), findsOneWidget);

        await tester.pumpWidget(_app(
          snackbarSubject('second message'),
          brightness: brightness,
        ));
        await tapSnackbar(tester);
        await tester.pump(const Duration(milliseconds: 300));

        expect(find.byType(SnackBar), findsOneWidget);
        expect(find.text('second message'), findsOneWidget);
        expect(find.text('first message'), findsNothing);
      }
    });

    // --- loading_placeholder.dart ---

    testWidgets('placeholder renders child shape and pulses in light theme', (tester) async {
      await tester.pumpWidget(_app(
        const LoadingPlaceholder(
          label: 'Loading',
          child: SizedBox(key: _shapeKey, width: 80, height: 40),
        ),
        brightness: Brightness.light,
      ));

      expect(find.byType(LoadingPlaceholder), findsOneWidget);
      expect(find.bySemanticsLabel('Loading'), findsOneWidget);
      expect(tester.getSize(find.byKey(_shapeKey)), const Size(80, 40));
      expect(
        find.descendant(
          of: find.byType(LoadingPlaceholder),
          matching: find.byType(FadeTransition),
        ),
        findsOneWidget,
      );
    });

    testWidgets('placeholder renders child shape and pulses in dark theme', (tester) async {
      await tester.pumpWidget(_app(
        const LoadingPlaceholder(
          label: 'Loading',
          child: SizedBox(key: _shapeKey, width: 80, height: 40),
        ),
        brightness: Brightness.dark,
      ));

      expect(find.byType(LoadingPlaceholder), findsOneWidget);
      expect(find.bySemanticsLabel('Loading'), findsOneWidget);
      expect(tester.getSize(find.byKey(_shapeKey)), const Size(80, 40));
      expect(
        find.descendant(
          of: find.byType(LoadingPlaceholder),
          matching: find.byType(FadeTransition),
        ),
        findsOneWidget,
      );
    });

    testWidgets('placeholder reduced motion is static opacity in both themes',
        (tester) async {
      for (final brightness in <Brightness>[Brightness.light, Brightness.dark]) {
        await tester.pumpWidget(MediaQuery(
          data: const MediaQueryData(disableAnimations: true),
          child: _app(
            const LoadingPlaceholder(
              label: 'Loading',
              child: SizedBox(key: _shapeKey, width: 80, height: 40),
            ),
            brightness: brightness,
          ),
        ));

        expect(
          find.descendant(
            of: find.byType(LoadingPlaceholder),
            matching: find.byType(FadeTransition),
          ),
          findsNothing,
        );
        expect(
          find.descendant(
            of: find.byType(LoadingPlaceholder),
            matching: find.byType(Opacity),
          ),
          findsOneWidget,
        );
      }
    });

    // --- lipsync_renderer.dart ---

    testWidgets('pet stays at rest scale at zero RMS and swells at high RMS in light theme',
        (tester) async {
      final controller = StreamController<LipSyncRmsData>();
      addTearDown(controller.close);

      await tester.pumpWidget(_app(
        LipSyncRenderer(frames: controller.stream),
        brightness: Brightness.light,
      ));
      await tester.pump();

      expect(
        tester.widget<AnimatedScale>(find.byKey(const Key('lip-sync-pet'))).scale,
        1.0,
      );
      expect(find.textContaining('No lip-sync frames'), findsOneWidget);

      controller.add(_frame(level: 1.0, seq: 0));
      await tester.pumpAndSettle();
      expect(
        tester.widget<AnimatedScale>(find.byKey(const Key('lip-sync-pet'))).scale,
        closeTo(1.7, 1e-9),
      );
      expect(find.textContaining('level 1.00'), findsOneWidget);
      expect(tester.takeException(), isNull);
    });

    testWidgets('dark theme pet: actor filter and non-monotonic seq ignored',
        (tester) async {
      final controller = StreamController<LipSyncRmsData>();
      addTearDown(controller.close);

      await tester.pumpWidget(_app(
        LipSyncRenderer(frames: controller.stream, actorId: 'pet'),
        brightness: Brightness.dark,
      ));
      await tester.pump();

      // Other actor ignored.
      controller.add(_frame(level: 0.9, seq: 0, actorId: 'other'));
      await tester.pumpAndSettle();
      expect(
        tester.widget<AnimatedScale>(find.byKey(const Key('lip-sync-pet'))).scale,
        1.0,
      );
      expect(find.textContaining('No lip-sync frames'), findsOneWidget);

      // Same actor flows through.
      controller.add(_frame(level: 0.5, seq: 1));
      await tester.pumpAndSettle();
      expect(
        tester.widget<AnimatedScale>(find.byKey(const Key('lip-sync-pet'))).scale,
        closeTo(1.35, 1e-9),
      );
      expect(find.textContaining('pet · level 0.50 · seq 1'), findsOneWidget);

      // Duplicate / lower seq ignored.
      controller.add(_frame(level: 0.1, seq: 1));
      controller.add(_frame(level: 0.1, seq: 0));
      await tester.pumpAndSettle();
      expect(
        tester.widget<AnimatedScale>(find.byKey(const Key('lip-sync-pet'))).scale,
        closeTo(1.35, 1e-9),
      );
      expect(find.textContaining('seq 1'), findsOneWidget);
      expect(find.textContaining('level 0.10'), findsNothing);
      expect(tester.takeException(), isNull);
    });
  });
}
