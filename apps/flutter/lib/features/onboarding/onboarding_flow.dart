// SPDX-License-Identifier: MIT
// Host for the V3 first-run flow: the header with the 5-item sliding window
// stepper, the active step, and the footer actions.
//
// The host owns the draft, the visible-step list and the commit. Steps never
// write the daemon; the host persists the draft on every advance and, on the
// finale, runs [StarterCardCommit], which atomically creates the card and
// writes `onboarding/v3-completed` through `onboarding.commit_starter`.

import 'dart:async';

import 'package:flutter/foundation.dart';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import '../../daemon_client/daemon_client.dart';
import '../../legacy/onboarding/use_starter_card_commit.dart';
import '../providers/provider_policy.dart';
import 'draft_store.dart';
import 'onboarding_strings.dart';
import 'step_defs.dart';
import 'steps/onboarding_step_view.dart';

/// The sliding window stepper: at most five step chips around the active one.
class OnboardingSlidingStepper extends StatelessWidget {
  const OnboardingSlidingStepper({
    super.key,
    required this.steps,
    required this.currentIndex,
    required this.onSelect,
    this.windowSize = 5,
  });

  final List<OnboardingStepDef> steps;
  final int currentIndex;
  final ValueChanged<int> onSelect;
  final int windowSize;

  @override
  Widget build(BuildContext context) {
    const strings = OnboardingStrings.instance;
    final size = windowSize.clamp(1, steps.length);
    final half = size ~/ 2;
    var start = currentIndex - half;
    if (start < 0) start = 0;
    if (start + size > steps.length) start = steps.length - size;
    final end = start + size;
    return Semantics(
      label: strings.stepperAriaLabel,
      child: SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            if (start > 0)
              IconButton(
                tooltip: strings.stepperPrevStep,
                icon: const Icon(Icons.chevron_left),
                onPressed: () => onSelect(currentIndex - 1),
              ),
            for (var index = start; index < end; index++)
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 2),
                child: ChoiceChip(
                  label: Text(onboardingStepLabel(steps[index])),
                  selected: index == currentIndex,
                  onSelected: (_) => onSelect(index),
                ),
              ),
            if (end < steps.length)
              IconButton(
                tooltip: strings.stepperNextStep,
                icon: const Icon(Icons.chevron_right),
                onPressed: () => onSelect(currentIndex + 1),
              ),
            IconButton(
              tooltip: strings.stepperJumpToStep,
              icon: const Icon(Icons.list),
              onPressed: () => _openAllSteps(context),
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _openAllSteps(BuildContext context) async {
    const strings = OnboardingStrings.instance;
    final theme = Theme.of(context);
    return showModalBottomSheet<void>(
      context: context,
      builder: (context) => SafeArea(
        child: ListView(
          shrinkWrap: true,
          children: <Widget>[
            Padding(
              padding: const EdgeInsets.all(12),
              child: Text(
                strings.stepperAllSteps.replaceAll(
                  '{count}',
                  '${steps.length}',
                ),
                style: theme.textTheme.titleSmall,
              ),
            ),
            for (var index = 0; index < steps.length; index++)
              ListTile(
                leading: Text('${index + 1}.'),
                title: Text(onboardingStepLabel(steps[index])),
                subtitle: Text(onboardingStepSubtitle(steps[index])),
                onTap: () {
                  Navigator.of(context).pop();
                  onSelect(index);
                },
              ),
          ],
        ),
      ),
    );
  }
}

/// The flow host.
class OnboardingFlow extends StatefulWidget {
  const OnboardingFlow({
    super.key,
    required this.client,
    required this.onFinish,
    required this.onSkip,
  });

  final DaemonClient client;

  /// The stage is ready: the starter card exists and the flags are written.
  final VoidCallback onFinish;

  /// The user dismissed setup: the skip flag is written.
  final VoidCallback onSkip;

  @override
  State<OnboardingFlow> createState() => _OnboardingFlowState();
}

class _OnboardingFlowState extends State<OnboardingFlow> {
  late final OnboardingDraftStore _store = OnboardingDraftStore(widget.client);
  OnboardingDraft? _draft;
  List<String> _availableProviders = const <String>[];
  OnboardingStepId _current = OnboardingStepId.welcome;
  bool _busy = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    final providersFuture = _loadProviderIds();
    final draft = await _store.load();
    final providers = await providersFuture;
    if (!mounted) return;
    setState(() {
      _draft = draft;
      _availableProviders = providers;
    });
  }

  Future<List<String>> _loadProviderIds() async {
    try {
      final providers = await widget.client.providersList();
      return [
        for (final row in providers)
          if (row['enabled'] == true && isChatAccount(row))
            row['id'] as String,
      ];
    } on Object {
      // Discovery is only a fallback hint; it must not prevent setup.
      return const <String>[];
    }
  }

  List<OnboardingStepDef> get _visible {
    final draft = _draft;
    if (draft == null) return onboardingStepDefs;
    return activeOnboardingSteps(draft.modules, hasNoVessel: draft.hasNoVessel);
  }

  int get _activeIndex {
    final visible = _visible;
    for (var index = 0; index < visible.length; index++) {
      if (visible[index].id == _current) return index;
    }
    return 0;
  }

  OnboardingStepSpec get _spec =>
      onboardingStepSpecs.firstWhere((spec) => spec.id == _current);

  Future<void> _goTo(int index) async {
    final draft = _draft;
    final visible = _visible;
    if (_busy || draft == null || index < 0 || index >= visible.length) return;
    setState(() => _busy = true);
    try {
      await _store.save(draft);
      if (!mounted) return;
      setState(() {
        _current = visible[index].id;
        _error = null;
        _busy = false;
      });
    } on Object {
      if (!mounted) return;
      setState(() {
        _busy = false;
        _error = 'Could not save setup. Check your choices and try again.';
      });
    }
  }

  Future<void> _next() async {
    if (_current == OnboardingStepId.finale) {
      await _commit();
      return;
    }
    await _goTo(_activeIndex + 1);
  }

  Future<void> _commit() async {
    final draft = _draft;
    if (draft == null || _busy) return;
    final provider = draft.llmProvider?.trim() ?? '';
    if (provider.isNotEmpty && !isProviderSelector(provider)) {
      setState(() => _error = 'Choose a supported provider in Consciousness.');
      return;
    }
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      // The daemon commits card + completion flag in one transaction, so a
      // failed write never strands the user past the gate or orphans a card.
      await StarterCardCommit(
        widget.client,
        draft: draft,
        nativePlatform: defaultTargetPlatform == TargetPlatform.iOS,
        availableProviders: _availableProviders,
      ).commit();
      if (!mounted) return;
      // These preferences are independent of the card/flag transaction. Never
      // turn a failed preference write into a retry that creates another card.
      for (final section in draft.preferenceSettings.entries) {
        try {
          await widget.client.settingsSet(section.key, section.value);
        } on Object {
          // Keep applying other sections and enter the stage after success.
        }
      }
      if (!mounted) return;
      widget.onFinish();
    } on Object {
      if (!mounted) return;
      setState(() {
        _busy = false;
        _error = 'Could not create your companion. Please try again.';
      });
    }
  }

  Future<void> _skip() async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      await _store.markSkipped();
      if (!mounted) return;
      widget.onSkip();
    } on Object {
      if (!mounted) return;
      setState(() {
        _busy = false;
        _error = 'Could not save your setup choice. Please try again.';
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    const strings = OnboardingStrings.instance;
    final theme = Theme.of(context);
    final draft = _draft;
    final visible = _visible;
    return Scaffold(
      appBar: AppBar(
        title: Text(strings.shellBrand),
        actions: <Widget>[
          IconButton(
            tooltip: strings.shellCloseSetup,
            icon: const Icon(Icons.close),
            onPressed: _busy ? null : _skip,
          ),
        ],
      ),
      body: draft == null
          ? const Center(child: CircularProgressIndicator())
          : Column(
              children: <Widget>[
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 8),
                  child: OnboardingSlidingStepper(
                    steps: visible,
                    currentIndex: _activeIndex,
                    onSelect: (index) => unawaited(_goTo(index)),
                  ),
                ),
                if (_error != null)
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 16),
                    child: Text(
                      _error!,
                      style: TextStyle(color: theme.colorScheme.error),
                    ),
                  ),
                Expanded(
                  child: OnboardingStepView(
                    key: ValueKey<OnboardingStepId>(_current),
                    spec: _spec,
                    draft: draft,
                    onNext: () => unawaited(_next()),
                    onPrevious: _activeIndex > 0
                        ? () => unawaited(_goTo(_activeIndex - 1))
                        : null,
                    busy: _busy,
                  ),
                ),
              ],
            ),
    );
  }
}
