// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:io';

import 'package:cupertino_ui/cupertino_ui.dart';
import 'package:flutter_localizations/flutter_localizations.dart'
    show GlobalWidgetsLocalizations;
import 'package:material_ui/material_ui.dart';

import 'daemon_client/daemon_client.dart';
import 'features/onboarding/first_run_gate.dart';
import 'features/onboarding/onboarding_flow.dart';
import 'l10n/app_localizations.dart';
import 'navigation/navigation_shell.dart';
import 'speech/lip_sync_rms_data.dart';
import 'theme/app_theme.dart';

final _generalLocaleTag = RegExp(
  r'^([A-Za-z]{2,8})(?:-([A-Za-z]{4}))?(?:-([A-Za-z]{2}|[0-9]{3}))?'
  r'(?:-(?:[A-Za-z0-9]{5,8}|[0-9][A-Za-z0-9]{3}))*'
  r'(?:-[0-9A-WY-Za-wy-z](?:-[A-Za-z0-9]{2,8})+)*'
  r'(?:-[xX](?:-[A-Za-z0-9]{1,8})+)?$',
);

/// Decode the language, script and region represented by a BCP-47 setting.
/// An empty language means system default; variants/extensions do not affect
/// Flutter's [Locale] but must still form a valid tag.
Locale? parseGeneralLocale(Object? raw) {
  if (raw is! String) return null;
  final match = _generalLocaleTag.firstMatch(raw.trim());
  if (match == null) return null;
  final script = match.group(2);
  return Locale.fromSubtags(
    languageCode: match.group(1)!.toLowerCase(),
    scriptCode: script == null
        ? null
        : '${script[0].toUpperCase()}${script.substring(1).toLowerCase()}',
    countryCode: match.group(3)?.toUpperCase(),
  );
}

/// Daemon preferences, including configured locales not yet translated by the
/// app. [Localizations.localeOf] remains the supported rendering locale.
class AnimaGeneralSettings extends InheritedWidget {
  const AnimaGeneralSettings({
    super.key,
    required this.locale,
    required this.disableTransitions,
    required super.child,
  });

  final Locale? locale;
  final bool disableTransitions;

  static AnimaGeneralSettings of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<AnimaGeneralSettings>()!;

  @override
  bool updateShouldNotify(AnimaGeneralSettings oldWidget) =>
      locale != oldWidget.locale ||
      disableTransitions != oldWidget.disableTransitions;
}

class AnimaApp extends StatefulWidget {
  const AnimaApp({
    super.key,
    required this.client,
    this.lipSync = const SizedBox.shrink(),
    this.lipSyncFrames,
    this.sceneStorageDirectory,
    SceneStorageDirectoryProvider? sceneStorageDirectoryProvider,
    this.firstRunDecision,
    this.hueDynamicTick = const Duration(seconds: 10),
    this.now,
  }) : sceneStorageDirectoryProvider =
           sceneStorageDirectoryProvider ?? defaultSceneStorageDirectory;

  final DaemonClient client;

  /// Optional renderer surface wired at app entry (client-local lip_sync).
  final Widget lipSync;

  /// Optional stream of lip-sync RMS frames for the navigation shell.
  final Stream<LipSyncRmsData>? lipSyncFrames;

  /// Optional client-local scene library directory (tests only).
  final Directory? sceneStorageDirectory;

  /// Resolves the production scene library directory.
  final SceneStorageDirectoryProvider sceneStorageDirectoryProvider;

  /// Overrides the daemon first-run flags (tests only).
  final FirstRunDecision? firstRunDecision;

  /// Dynamic hue cadence and clock; injectable for deterministic clients/tests.
  final Duration hueDynamicTick;
  final DateTime Function()? now;

  @override
  State<AnimaApp> createState() => _AnimaAppState();
}

class _AnimaAppState extends State<AnimaApp> {
  // Until the daemon replies we use its own serde defaults, not a fabricated
  // palette. The daemon is the only owner of these sections.
  AppThemeSettings _themeSettings = AppThemeSettings.daemonDefaults;
  ThemeData _theme = AppTheme.fromParsed(
    AppThemeSettings.daemonDefaults,
    disableTransitions: true,
  );
  Locale? _locale;
  bool _disableTransitions = true;
  bool _reduceMotion = false;
  Timer? _hueTimer;
  StreamSubscription<DaemonStatus>? _statusSub;
  late final void Function() _eventUnsub;
  bool _wasConnected = false;
  int _themeReadGeneration = 0;
  int _generalReadGeneration = 0;

  /// `null` until the first-run flags have been read; only the gate may show
  /// the V3 wizard, and a null decision keeps the startup spinner up.
  FirstRunDecision? _firstRun;

  @override
  void initState() {
    super.initState();
    _wasConnected = widget.client.snapshot.isConnected;
    _statusSub = widget.client.statusStream.listen((status) {
      final connected = status.state == DaemonConnectionState.connected;
      if (connected && !_wasConnected) {
        unawaited(_loadTheme());
        unawaited(_loadGeneral());
        unawaited(_decideFirstRun());
      }
      _wasConnected = connected;
    });
    _eventUnsub = widget.client.onEvent(_onDaemonEvent);
    unawaited(_loadTheme());
    unawaited(_loadGeneral());
    unawaited(_decideFirstRun());
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _reduceMotion = MediaQuery.disableAnimationsOf(context);
    _rebuildTheme();
    _syncHueTimer();
  }

  @override
  void didUpdateWidget(covariant AnimaApp oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.hueDynamicTick != oldWidget.hueDynamicTick) {
      _hueTimer?.cancel();
      _hueTimer = null;
    }
    _rebuildTheme();
    _syncHueTimer();
  }

  void _rebuildTheme() {
    _theme = AppTheme.fromParsed(
      _themeSettings,
      now: widget.now,
      disableTransitions: _disableTransitions,
      reduceMotion: _reduceMotion,
    );
  }

  void _syncHueTimer() {
    if (!_themeSettings.hueDynamic || _reduceMotion) {
      _hueTimer?.cancel();
      _hueTimer = null;
      return;
    }
    _hueTimer ??= Timer.periodic(widget.hueDynamicTick, (_) {
      setState(_rebuildTheme);
    });
  }

  @override
  void dispose() {
    _hueTimer?.cancel();
    _eventUnsub();
    _statusSub?.cancel();
    super.dispose();
  }

  void _onDaemonEvent(GatewayEventFrame event) {
    if (event.topic != EventTopic.settingsChanged) return;
    switch (event.data['section']) {
      case 'theme':
        unawaited(_loadTheme());
      case 'general':
        unawaited(_loadGeneral());
    }
  }

  /// Ask the gate whether the V3 wizard is still needed. A reconnect re-reads
  /// the flags so a completion in another window is honoured.
  Future<void> _decideFirstRun() async {
    final decision =
        widget.firstRunDecision ?? await FirstRunGate(widget.client).decide();
    if (!mounted) return;
    setState(() => _firstRun = decision);
  }

  Future<void> _loadTheme() async {
    final generation = ++_themeReadGeneration;
    try {
      final settings = await widget.client.settingsGet('theme');
      if (!mounted || generation != _themeReadGeneration) return;
      setState(() {
        _themeSettings = AppThemeSettings.fromSettings(settings);
        _rebuildTheme();
      });
      _syncHueTimer();
    } catch (_) {
      // An unreachable daemon leaves its defaults in place. Never write a
      // local fallback back: the daemon owns this section.
    }
  }

  Future<void> _loadGeneral() async {
    final generation = ++_generalReadGeneration;
    try {
      final settings = await widget.client.settingsGet('general');
      if (!mounted || generation != _generalReadGeneration) return;
      setState(() {
        _locale = parseGeneralLocale(settings['language']);
        _disableTransitions = settings['disableTransitions'] is bool
            ? settings['disableTransitions'] as bool
            : true;
        _rebuildTheme();
      });
    } catch (_) {
      // Keep the last daemon preferences (or its defaults before the first read).
    }
  }

  void _enterStage() => setState(() => _firstRun = FirstRunDecision.enterStage);

  @override
  Widget build(BuildContext context) {
    final firstRun = _firstRun;
    final Widget home;
    switch (firstRun) {
      case null:
        home = const Scaffold(body: Center(child: CircularProgressIndicator()));
      case FirstRunDecision.onboard:
        home = OnboardingFlow(
          client: widget.client,
          onFinish: _enterStage,
          onSkip: _enterStage,
        );
      case FirstRunDecision.enterStage:
        home = Column(
          children: <Widget>[
            Expanded(
              child: NavigationShell(
                client: widget.client,
                lipSyncFrames: widget.lipSyncFrames,
                sceneStorageDirectory: widget.sceneStorageDirectory,
                sceneStorageDirectoryProvider:
                    widget.sceneStorageDirectoryProvider,
              ),
            ),
            widget.lipSync,
          ],
        );
    }
    return AnimaGeneralSettings(
      locale: _locale,
      disableTransitions: _disableTransitions,
      child: MaterialApp(
        title: 'Anima',
        debugShowCheckedModeBanner: false,
        theme: _theme,
        locale: _locale,
        localizationsDelegates: const <LocalizationsDelegate<dynamic>>[
          AppLocalizations.delegate,
          GlobalMaterialLocalizations.delegate,
          GlobalWidgetsLocalizations.delegate,
          GlobalCupertinoLocalizations.delegate,
        ],
        supportedLocales: AppLocalizations.supportedLocales,
        localeResolutionCallback: (locale, supportedLocales) =>
            supportedLocales.contains(locale) ? locale! : const Locale('en'),
        home: home,
      ),
    );
  }
}
