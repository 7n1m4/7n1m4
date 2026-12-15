// SPDX-License-Identifier: GPL-3.0-or-later

import 'package:flutter/material.dart';
import 'package:flutter/semantics.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/connection/connection_settings_screen.dart';

void main() {
  Widget screen({
    required Future<void> Function(ConnectionSettings) onConnect,
    Future<ConnectionSettings?> Function()? discover,
  }) =>
      MaterialApp(
        home: Scaffold(
          body: ConnectionSettingsScreen(
            onConnect: onConnect,
            onDisconnect: () async {},
            discover: discover,
          ),
        ),
      );

  Future<void> connect(WidgetTester tester) async {
    await tester.enterText(find.widgetWithText(TextFormField, 'Auth token'), 'tok');
    // Host's controller has a rebuild listener, so re-entering its value
    // refreshes the form's build-time validators to see the token typed above.
    await tester.enterText(find.widgetWithText(TextFormField, 'Host'), '127.0.0.1');
    // The form is a plain Column (not scrollable); call onPressed directly the
    // same way settings_screen_test.dart does, bypassing off-screen hit-testing.
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Connect'))
        .onPressed!();
    await tester.pumpAndSettle();
  }

  testWidgets('renders an optional CA certificate path field', (tester) async {
    await tester.pumpWidget(screen(onConnect: (_) async {}));

    expect(find.widgetWithText(TextFormField, 'CA certificate path'), findsOneWidget);
    expect(find.textContaining('daemon setup'), findsOneWidget);
  });

  testWidgets('a filled CA path reaches onConnect as caCertPath', (tester) async {
    ConnectionSettings? captured;
    await tester.pumpWidget(screen(onConnect: (settings) async {
      captured = settings;
    }));

    await tester.enterText(
      find.widgetWithText(TextFormField, 'CA certificate path'),
      '/etc/anima/ca.pem',
    );
    await connect(tester);

    expect(captured, isNotNull);
    expect(captured!.caCertPath, '/etc/anima/ca.pem');
  });

  testWidgets('a blank or whitespace-only CA path reaches onConnect as null',
      (tester) async {
    final captured = <ConnectionSettings?>[];
    await tester.pumpWidget(screen(onConnect: (settings) async {
      captured.add(settings);
    }));

    await connect(tester); // untouched blank field
    await tester.enterText(
      find.widgetWithText(TextFormField, 'CA certificate path'),
      '   ',
    );
    await connect(tester); // whitespace-only

    expect(captured, hasLength(2));
    expect(captured[0]!.caCertPath, isNull);
    expect(captured[1]!.caCertPath, isNull);
  });

  testWidgets(
    'discovery prefills endpoint fields but preserves a typed token',
    (tester) async {
      ConnectionSettings? captured;
      var discoverCalls = 0;
      await tester.pumpWidget(
        screen(
          onConnect: (settings) async => captured = settings,
          discover: () async {
            discoverCalls++;
            return const ConnectionSettings(
              host: '192.0.2.10',
              port: 7443,
              scheme: 'wss',
              caCertPath: '/etc/anima/discovered-ca.pem',
              authToken: 'DAEMON-TOKEN-MUST-NOT-BE-ADOPTED',
            );
          },
        ),
      );

      await tester.enterText(
        find.widgetWithText(TextFormField, 'Auth token'),
        'user-typed-token',
      );
      // Plain Column: call onPressed directly to bypass off-screen hit-testing.
      tester
          .widget<OutlinedButton>(
            find.widgetWithText(OutlinedButton, 'Detect from daemon'),
          )
          .onPressed!();
      await tester.pumpAndSettle();

      expect(discoverCalls, 1);
      expect(
        tester
            .widget<TextFormField>(find.widgetWithText(TextFormField, 'Host'))
            .controller!
            .text,
        '192.0.2.10',
      );
      expect(
        tester
            .widget<TextFormField>(find.widgetWithText(TextFormField, 'Port'))
            .controller!
            .text,
        '7443',
      );
      expect(
        tester
            .widget<TextFormField>(
              find.widgetWithText(TextFormField, 'CA certificate path'),
            )
            .controller!
            .text,
        '/etc/anima/discovered-ca.pem',
      );
      expect(
        tester
            .widget<TextFormField>(
              find.widgetWithText(TextFormField, 'Auth token'),
            )
            .controller!
            .text,
        'user-typed-token',
      );

      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, 'Connect'))
          .onPressed!();
      await tester.pumpAndSettle();

      expect(captured, isNotNull);
      final discovered = captured!;
      expect(discovered.host, '192.0.2.10');
      expect(discovered.port, 7443);
      expect(discovered.scheme, 'wss');
      expect(discovered.caCertPath, '/etc/anima/discovered-ca.pem');
      expect(discovered.authToken, 'user-typed-token');
    },
  );

  testWidgets('a failed discovery shows a safe error and re-enables buttons',
      (tester) async {
    final semanticsHandle = tester.ensureSemantics();
    await tester.pumpWidget(screen(
      onConnect: (_) async {},
      discover: () async => throw StateError('busctl missing'),
    ));
    await tester.tap(find.widgetWithText(OutlinedButton, 'Detect from daemon'));
    await tester.pumpAndSettle();

    const errorText = 'Connection failed. Check the daemon and retry.';
    try {
      expect(find.text(errorText), findsOneWidget);
      final announced = find.semantics.byLabel(errorText).evaluate();
      expect(announced, hasLength(1),
          reason: 'the error banner must be announced once');
      expect(announced.single.hasFlag(SemanticsFlag.isLiveRegion), isTrue);
      expect(
        tester
            .widget<OutlinedButton>(
              find.widgetWithText(OutlinedButton, 'Detect from daemon'),
            )
            .onPressed,
        isNotNull,
      );
      expect(
        tester
            .widget<FilledButton>(find.widgetWithText(FilledButton, 'Connect'))
            .onPressed,
        isNotNull,
      );
    } finally {
      semanticsHandle.dispose();
    }
  });

  testWidgets('retry uses edited connection fields after failure',
      (tester) async {
    final captured = <ConnectionSettings>[];
    var attempts = 0;
    await tester.pumpWidget(screen(onConnect: (settings) async {
      attempts++;
      captured.add(settings);
      if (attempts == 1) throw StateError('daemon unreachable');
    }));

    await tester.enterText(find.widgetWithText(TextFormField, 'Host'), '192.0.2.10');
    await tester.enterText(find.widgetWithText(TextFormField, 'Port'), '9999');
    await tester.enterText(find.widgetWithText(TextFormField, 'Auth token'), 'tok');
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Connect'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(attempts, 1);
    expect(captured.single.host, '192.0.2.10');
    expect(captured.single.port, 9999);
    expect(find.text('Connection failed. Check the daemon and retry.'), findsOneWidget);
    final button = find.widgetWithText(FilledButton, 'Connect');
    await tester.ensureVisible(button);
    await tester.pumpAndSettle();
    expect(button.hitTestable(), findsOneWidget);

    // Correct the endpoint to loopback and resubmit.
    await tester.enterText(find.widgetWithText(TextFormField, 'Host'), '127.0.0.1');
    await tester.enterText(find.widgetWithText(TextFormField, 'Port'), '6121');
    await tester.pumpAndSettle();
    await tester.ensureVisible(button);
    await tester.pumpAndSettle();
    await tester.tap(button);
    await tester.pumpAndSettle();

    expect(attempts, 2);
    expect(captured, hasLength(2));
    expect(captured[1].host, '127.0.0.1');
    expect(captured[1].port, 6121);
    expect(captured[1].authToken, 'tok');
    expect(find.text('Connection failed. Check the daemon and retry.'), findsNothing);
  });

  testWidgets('token typed last connects without a validation error',
      (tester) async {
    ConnectionSettings? captured;
    await tester.pumpWidget(screen(onConnect: (settings) async {
      captured = settings;
    }));

    // Token entered LAST, with no host/port edit afterwards to refresh
    // the build-captured settings the token validator used to close over.
    await tester.enterText(
      find.widgetWithText(TextFormField, 'Auth token'),
      '  last-token  ',
    );
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Connect'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(find.text('Auth token is required to connect.'), findsNothing);
    expect(captured, isNotNull);
    expect(captured!.authToken, 'last-token');
  });

  testWidgets('an invalid port with a filled CA path does not connect',
      (tester) async {
    ConnectionSettings? captured;
    await tester.pumpWidget(screen(onConnect: (settings) async {
      captured = settings;
    }));

    await tester.enterText(
      find.widgetWithText(TextFormField, 'CA certificate path'),
      '/etc/anima/ca.pem',
    );
    await tester.enterText(find.widgetWithText(TextFormField, 'Port'), '70000');
    await connect(tester);

    expect(find.text('Port must be between 1 and 65535.'), findsOneWidget);
    expect(captured, isNull);
  });
}
