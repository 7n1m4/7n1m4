// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:io';

import 'package:anima_control/app.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/first_run_gate.dart';
import 'package:anima_control/l10n/app_localizations.dart';
import 'package:anima_control/theme/app_theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/fakes.dart';

Future<Directory> _noSceneLibrary() async =>
    throw StateError('scene library unavailable in tests');

class _SettingsClient extends FakeChatClient {
  final Map<String, Map<String, dynamic>> sections = <String, Map<String, dynamic>>{
    'theme': <String, dynamic>{},
    'general': <String, dynamic>{},
  };
  final Map<String, List<Completer<Map<String, dynamic>>>> pending =
      <String, List<Completer<Map<String, dynamic>>>>{};
  final Set<String> queued = <String>{};
  final Set<String> failing = <String>{};
  final List<String> reads = <String>[];

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    reads.add(section);
    if (failing.contains(section)) throw StateError('unreachable daemon');
    if (queued.contains(section)) {
      final completer = Completer<Map<String, dynamic>>();
      pending.putIfAbsent(section, () => <Completer<Map<String, dynamic>>>[])
          .add(completer);
      return completer.future;
    }
    return sections[section] ?? const <String, dynamic>{};
  }

  void changed(String section, {EventTopic topic = EventTopic.settingsChanged}) {
    emitEvent(GatewayEventFrame(
      topic: topic,
      rawTopic: 'settings.changed',
      data: <String, dynamic>{'section': section},
    ));
  }
}

Future<void> _pumpApp(WidgetTester tester, _SettingsClient client) async {
  await tester.pumpWidget(AnimaApp(
    client: client,
    firstRunDecision: FirstRunDecision.onboard,
    sceneStorageDirectoryProvider: _noSceneLibrary,
  ));
  await tester.pump();
  await tester.pump();
}

MaterialApp _app(WidgetTester tester) =>
    tester.widget<MaterialApp>(find.byType(MaterialApp));

BuildContext _localizedContext(WidgetTester tester) =>
    tester.element(find.byType(Scaffold).first);

void main() {
  group('dynamic hue', () {
    test('the injected clock shifts only dynamic seeds and wraps each hour', () {
      final start = DateTime.fromMillisecondsSinceEpoch(0, isUtc: true);
      final quarter = start.add(const Duration(minutes: 15));
      final cycle = start.add(const Duration(hours: 1));
      final fixed = AppTheme.seedColor(220.44, 1.0);
      expect(
        AppTheme.seedColor(220.44, 0.0, hueDynamic: true),
        AppTheme.seedColor(220.44, 0.0),
      );
      expect(AppTheme.seedColor(220.44, 1.0, now: () => quarter), fixed);
      expect(
        AppTheme.seedColor(220.44, 1.0, hueDynamic: true, now: () => start),
        fixed,
      );
      expect(
        AppTheme.seedColor(220.44, 1.0, hueDynamic: true, now: () => quarter),
        isNot(fixed),
      );
      expect(
        AppTheme.seedColor(220.44, 1.0, hueDynamic: true, now: () => cycle),
        fixed,
      );
      expect(
        AppTheme.seedColor(220.44, 1.0, now: () => throw StateError('unused')),
        fixed,
      );
      const dynamicSettings = AppThemeSettings(
        hue: 220.44,
        hueDynamic: true,
        chromaMultiplier: 1.0,
        dark: true,
      );
      expect(
        AppTheme.fromParsed(dynamicSettings, now: () => quarter).colorScheme,
        isNot(AppTheme.fromParsed(dynamicSettings, now: () => start).colorScheme),
      );
      expect(
        AppTheme.fromParsed(dynamicSettings, now: () => quarter, reduceMotion: true)
            .colorScheme,
        AppTheme.fromSettings(const <String, dynamic>{}).colorScheme,
      );
    });

    testWidgets('ticks update hue, switching dynamic off cancels the clock',
        (tester) async {
      final client = _SettingsClient();
      addTearDown(client.dispose);
      client.sections['theme'] = <String, dynamic>{'hueDynamic': true};
      var time = DateTime.fromMillisecondsSinceEpoch(0, isUtc: true);
      var clockReads = 0;
      await tester.pumpWidget(AnimaApp(
        client: client,
        firstRunDecision: FirstRunDecision.onboard,
        now: () {
          clockReads++;
          return time;
        },
        hueDynamicTick: const Duration(seconds: 1),
        sceneStorageDirectoryProvider: _noSceneLibrary,
      ));
      await tester.pump();
      await tester.pump();
      final original = _app(tester).theme!.colorScheme;
      final readsAfterLoad = clockReads;
      time = time.add(const Duration(minutes: 15));
      await tester.pump(const Duration(seconds: 1));
      expect(_app(tester).theme!.colorScheme, isNot(original));
      expect(clockReads, readsAfterLoad + 1);

      client.sections['theme'] = <String, dynamic>{'hueDynamic': false};
      client.changed('theme');
      await tester.pump();
      expect(_app(tester).theme!.colorScheme, original);
      final readsAfterDisable = clockReads;
      await tester.pump(const Duration(seconds: 5));
      expect(clockReads, readsAfterDisable);
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('disposing a dynamic app cancels its periodic timer', (tester) async {
      final client = _SettingsClient();
      addTearDown(client.dispose);
      client.sections['theme'] = <String, dynamic>{'hueDynamic': true};
      var clockReads = 0;
      await tester.pumpWidget(AnimaApp(
        client: client,
        firstRunDecision: FirstRunDecision.onboard,
        hueDynamicTick: const Duration(seconds: 1),
        now: () {
          clockReads++;
          return DateTime.fromMillisecondsSinceEpoch(clockReads * 900000);
        },
      ));
      await tester.pump();
      await tester.pumpWidget(const SizedBox.shrink());
      final readsAfterDispose = clockReads;
      await tester.pump(const Duration(seconds: 3));
      expect(clockReads, readsAfterDispose);
      expect(tester.takeException(), isNull);
    });

    testWidgets('platform accessibility preferences stop and resume hue ticks',
        (tester) async {
      final client = _SettingsClient();
      addTearDown(client.dispose);
      addTearDown(tester.binding.platformDispatcher.clearAccessibilityFeaturesTestValue);
      client.sections['theme'] = <String, dynamic>{'hueDynamic': true};
      var clockReads = 0;
      await tester.pumpWidget(AnimaApp(
        client: client,
        firstRunDecision: FirstRunDecision.onboard,
        hueDynamicTick: const Duration(seconds: 1),
        now: () {
          clockReads++;
          return DateTime.fromMillisecondsSinceEpoch(clockReads * 900000);
        },
      ));
      await tester.pump();
      await tester.pump();
      tester.binding.platformDispatcher.accessibilityFeaturesTestValue =
          const FakeAccessibilityFeatures(disableAnimations: true);
      await tester.pump();
      final frozenReads = clockReads;
      await tester.pump(const Duration(seconds: 3));
      expect(clockReads, frozenReads);
      tester.binding.platformDispatcher.accessibilityFeaturesTestValue =
          const FakeAccessibilityFeatures();
      await tester.pump();
      final resumedReads = clockReads;
      await tester.pump(const Duration(seconds: 1));
      expect(clockReads, resumedReads + 1);
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('changing hue cadence replaces rather than duplicates its timer',
        (tester) async {
      final client = _SettingsClient();
      addTearDown(client.dispose);
      client.sections['theme'] = <String, dynamic>{'hueDynamic': true};
      var clockReads = 0;
      DateTime now() {
        clockReads++;
        return DateTime.fromMillisecondsSinceEpoch(clockReads * 900000);
      }
      Widget app(Duration tick) => AnimaApp(
        client: client,
        firstRunDecision: FirstRunDecision.onboard,
        hueDynamicTick: tick,
        now: now,
      );
      await tester.pumpWidget(app(const Duration(seconds: 1)));
      await tester.pump();
      await tester.pumpWidget(app(const Duration(seconds: 2)));
      final readsAfterUpdate = clockReads;
      await tester.pump(const Duration(seconds: 1));
      expect(clockReads, readsAfterUpdate);
      await tester.pump(const Duration(seconds: 1));
      expect(clockReads, readsAfterUpdate + 1);
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('reduced motion freezes hue and live preferences restart it',
        (tester) async {
      final client = _SettingsClient();
      addTearDown(client.dispose);
      client.sections['theme'] = <String, dynamic>{'hueDynamic': true};
      var clockReads = 0;
      Widget app(bool reduceMotion) => MediaQuery(
        data: MediaQueryData(disableAnimations: reduceMotion),
        child: AnimaApp(
          client: client,
          firstRunDecision: FirstRunDecision.onboard,
          now: () {
            clockReads++;
            return DateTime.fromMillisecondsSinceEpoch(clockReads * 900000);
          },
          hueDynamicTick: const Duration(seconds: 1),
        ),
      );
      await tester.pumpWidget(app(true));
      await tester.pump();
      await tester.pump(const Duration(seconds: 3));
      expect(clockReads, 0);
      await tester.pumpWidget(app(false));
      final resumedReads = clockReads;
      expect(resumedReads, greaterThan(0));
      await tester.pump(const Duration(seconds: 1));
      expect(clockReads, resumedReads + 1);
      await tester.pumpWidget(app(true));
      final frozenReads = clockReads;
      await tester.pump(const Duration(seconds: 3));
      expect(clockReads, frozenReads);
      await tester.pumpWidget(const SizedBox.shrink());
    });
  });

  test('general language parsing is canonical and rejects malformed values', () {
    for (final entry in <String, Locale>{
      'en': const Locale('en'),
      'en-US': const Locale('en', 'US'),
      'ja': const Locale('ja'),
      'zh-Hans': const Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
      'zh-CN': const Locale('zh', 'CN'),
      'ko': const Locale('ko'),
      ' ZH-hANT-tw ': const Locale.fromSubtags(
        languageCode: 'zh', scriptCode: 'Hant', countryCode: 'TW'),
      'es-419': const Locale('es', '419'),
      'en-1234': const Locale('en'),
      'de-DE-1996': const Locale('de', 'DE'),
      'en-US-u-hc-h12': const Locale('en', 'US'),
      'en-x-private': const Locale('en'),
    }.entries) {
      expect(parseGeneralLocale(entry.key), entry.value);
    }
    for (final raw in <Object?>[
      null, 42, true, '', '  ', 'en_US', 'not--a-tag', 'ja-', '-en', '1n', 'en-12',
    ]) {
      expect(parseGeneralLocale(raw), isNull, reason: '$raw');
    }
  });

  testWidgets('hydrates configured language and disables transitions on connect',
      (tester) async {
    final client = _SettingsClient();
    addTearDown(client.dispose);
    client.emitStatus(DaemonConnectionState.connected);
    client.sections['general'] = <String, dynamic>{
      'language': 'ja',
      'disableTransitions': true,
    };

    await _pumpApp(tester, client);

    expect(client.reads, contains('general'));
    expect(_app(tester).locale, const Locale('ja'));
    final general = AnimaGeneralSettings.of(_localizedContext(tester));
    expect(general.locale, const Locale('ja'));
    expect(general.disableTransitions, isTrue);
    expect(_app(tester).supportedLocales, AppLocalizations.supportedLocales);
    expect(Localizations.localeOf(_localizedContext(tester)), const Locale('en'));
    expect(AppLocalizations.of(_localizedContext(tester)), isNotNull);
    expect(tester.takeException(), isNull);
  });

  testWidgets('general changes reload language and transitions without reconnect',
      (tester) async {
    final client = _SettingsClient();
    addTearDown(client.dispose);
    client.sections['general'] = <String, dynamic>{
      'language': 'en',
      'disableTransitions': false,
    };
    await _pumpApp(tester, client);
    expect(_app(tester).locale, const Locale('en'));
    final animatedTransitions = _app(tester).theme!.pageTransitionsTheme;
    client.sections['general'] = <String, dynamic>{
      'language': 'en',
      'disableTransitions': true,
    };
    client.changed('general');
    await tester.pump();
    expect(AnimaGeneralSettings.of(_localizedContext(tester)).disableTransitions,
        isTrue);

    for (final entry in <String, Locale?>{
      'zh-Hans': const Locale.fromSubtags(languageCode: 'zh', scriptCode: 'Hans'),
      'en-US': const Locale('en', 'US'),
      'ko': const Locale('ko'),
      'not--a-tag': null,
    }.entries) {
      client.sections['general'] = <String, dynamic>{
        'language': entry.key,
        'disableTransitions': true,
      };
      client.changed('general');
      await tester.pump();
      await tester.pump();
      expect(_app(tester).locale, entry.value);
      expect(_app(tester).theme!.pageTransitionsTheme, isNot(animatedTransitions));
      expect(Localizations.localeOf(_localizedContext(tester)), const Locale('en'));
      expect(tester.takeException(), isNull);
    }

    client.sections['general'] = <String, dynamic>{
      'language': 'en',
      'disableTransitions': false,
    };
    client.changed('general');
    await tester.pump();
    expect(_app(tester).theme!.pageTransitionsTheme, animatedTransitions);
  });

  testWidgets('general reloads ignore stale replies and preserve state on failure',
      (tester) async {
    final client = _SettingsClient()..queued.add('general');
    addTearDown(client.dispose);
    await _pumpApp(tester, client);
    expect(_app(tester).locale, isNull);
    client.changed('general');
    await tester.pump();
    client.pending['general']![1].complete(<String, dynamic>{
      'language': 'ko', 'disableTransitions': false,
    });
    await tester.pump();
    await tester.pump();
    expect(_app(tester).locale, const Locale('ko'));
    client.pending['general']![0].complete(<String, dynamic>{
      'language': 'ja', 'disableTransitions': true,
    });
    await tester.pump();
    await tester.pump();
    expect(_app(tester).locale, const Locale('ko'));
    final theme = _app(tester).theme;
    client.failing.add('general');
    client.changed('general');
    await tester.pump();
    expect(_app(tester).locale, const Locale('ko'));
    expect(_app(tester).theme, theme);
  });

  testWidgets('general rehydrates on reconnect but ignores unrelated events',
      (tester) async {
    final client = _SettingsClient();
    addTearDown(client.dispose);
    await _pumpApp(tester, client);
    client.sections['general'] = <String, dynamic>{
      'language': 'ja', 'disableTransitions': false,
    };
    final reads = client.reads.length;
    client.changed('captions');
    client.changed('general', topic: EventTopic.statusChanged);
    await tester.pump();
    expect(client.reads, hasLength(reads));
    client.emitStatus(DaemonConnectionState.reconnecting);
    await tester.pump();
    client.emitStatus(DaemonConnectionState.connected);
    await tester.pump();
    await tester.pump();
    expect(_app(tester).locale, const Locale('ja'));
    expect(AnimaGeneralSettings.of(_localizedContext(tester)).disableTransitions,
        isFalse);
  });

  testWidgets('general defaults survive failure and late disposal replies',
      (tester) async {
    final client = _SettingsClient()..failing.add('general');
    addTearDown(client.dispose);
    await _pumpApp(tester, client);
    expect(_app(tester).locale, isNull);
    expect(AnimaGeneralSettings.of(_localizedContext(tester)).disableTransitions,
        isTrue);
    client.failing.clear();
    client.sections['general'] = <String, dynamic>{
      'language': false,
      'disableTransitions': 'false',
    };
    client.changed('general');
    await tester.pump();
    expect(_app(tester).locale, isNull);
    expect(AnimaGeneralSettings.of(_localizedContext(tester)).disableTransitions,
        isTrue);
    client.queued.add('general');
    client.changed('general');
    await tester.pump();
    await tester.pumpWidget(const SizedBox.shrink());
    client.pending['general']!.single.complete(<String, dynamic>{
      'language': 'ja', 'disableTransitions': false,
    });
    await tester.pump();
    final reads = client.reads.length;
    client.changed('general');
    await tester.pump();
    expect(client.reads, hasLength(reads));
    expect(tester.takeException(), isNull);
  });

  testWidgets('disabled transitions return the page immediately on every platform',
      (tester) async {
    final client = _SettingsClient();
    addTearDown(client.dispose);
    client.sections['general'] = <String, dynamic>{'disableTransitions': true};
    await _pumpApp(tester, client);

    final context = _localizedContext(tester);
    final transitions = _app(tester).theme!.pageTransitionsTheme;
    const child = SizedBox(key: ValueKey<String>('instant-page'));
    final route = MaterialPageRoute<void>(builder: (_) => child);
    for (final platform in TargetPlatform.values) {
      final builder = transitions.builders[platform];
      expect(builder, isNotNull, reason: 'missing $platform transition policy');
      expect(builder!.transitionDuration, Duration.zero);
      expect(builder.reverseTransitionDuration, Duration.zero);
      expect(
        builder.buildTransitions<void>(
          route,
          context,
          const AlwaysStoppedAnimation<double>(0.25),
          const AlwaysStoppedAnimation<double>(0.75),
          child,
        ),
        same(child),
      );
    }
    route.dispose();
  });
}
