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

class AnimaApp extends StatefulWidget {
  const AnimaApp({
    super.key,
    required this.client,
    this.lipSync = const SizedBox.shrink(),
    this.lipSyncFrames,
    this.sceneStorageDirectory,
    SceneStorageDirectoryProvider? sceneStorageDirectoryProvider,
    this.firstRunDecision,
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

  @override
  State<AnimaApp> createState() => _AnimaAppState();
}

class _AnimaAppState extends State<AnimaApp> {
  // Until the daemon replies we use its own serde defaults, not a fabricated
  // palette. The daemon is the only owner of this section.
  ThemeData _theme = AppTheme.fromParsed(AppThemeSettings.daemonDefaults);
  StreamSubscription<DaemonStatus>? _statusSub;
  late final void Function() _eventUnsub;
  bool _wasConnected = false;
  int _themeReadGeneration = 0;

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
        unawaited(_decideFirstRun());
      }
      _wasConnected = connected;
    });
    _eventUnsub = widget.client.onEvent(_onDaemonEvent);
    unawaited(_loadTheme());
    unawaited(_decideFirstRun());
  }

  @override
  void dispose() {
    _eventUnsub();
    _statusSub?.cancel();
    super.dispose();
  }

  void _onDaemonEvent(GatewayEventFrame event) {
    if (event.topic == EventTopic.settingsChanged &&
        event.data['section'] == 'theme') {
      unawaited(_loadTheme());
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
      setState(() => _theme = AppTheme.fromSettings(settings));
    } catch (_) {
      // An unreachable daemon leaves its defaults in place. Never write a
      // local fallback back: the daemon owns this section.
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
    return MaterialApp(
      title: 'Anima',
      debugShowCheckedModeBanner: false,
      theme: _theme,
      localizationsDelegates: const <LocalizationsDelegate<dynamic>>[
        AppLocalizations.delegate,
        GlobalMaterialLocalizations.delegate,
        GlobalWidgetsLocalizations.delegate,
        GlobalCupertinoLocalizations.delegate,
      ],
      supportedLocales: const <Locale>[Locale('en')],
      home: home,
    );
  }
}
