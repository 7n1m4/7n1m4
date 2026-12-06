// SPDX-License-Identifier: GPL-3.0-or-later
// Shared plumbing for the V3 first-run steps: the step contract plus the small
// primitives (page frame, heading, section card, toggle row, choice chip, text
// field, dropdown, footer) the generic step view composes.

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';

import '../draft_store.dart';
import '../onboarding_strings.dart';
import '../step_defs.dart';

/// What a step needs from the host: the draft, the step definition, and the
/// navigation callbacks.
abstract interface class OnboardingStep {
  /// The step this widget renders.
  OnboardingStepDef get step;

  /// The editable draft, owned by the host.
  OnboardingDraft get draft;

  /// Advance to the next visible step.
  VoidCallback get onNext;

  /// Go back to the previous visible step; `null` on the first step.
  VoidCallback? get onPrevious;
}

/// The frame every step renders inside: a scrolling column with a centered
/// [child] constrained to [maxWidth].
class OnboardingStepFrame extends StatelessWidget {
  const OnboardingStepFrame({
    super.key,
    required this.child,
    this.maxWidth = 720,
  });

  final Widget child;
  final double maxWidth;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 24),
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: maxWidth),
          child: child,
        ),
      ),
    );
  }
}

/// A step's heading: title, description and the companion greeting card.
class OnboardingStepHeading extends StatelessWidget {
  const OnboardingStepHeading({
    super.key,
    required this.title,
    required this.description,
    this.greeting,
  });

  final String title;
  final String description;
  final String? greeting;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        Text(title, style: theme.textTheme.headlineSmall),
        const SizedBox(height: 4),
        Text(description, style: theme.textTheme.bodySmall),
        if (greeting != null && greeting!.isNotEmpty) ...<Widget>[
          const SizedBox(height: 12),
          Card(
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Text(greeting!, style: theme.textTheme.bodyMedium),
            ),
          ),
        ],
      ],
    );
  }
}

/// A titled group of widgets inside a step.
class OnboardingSection extends StatelessWidget {
  const OnboardingSection({
    super.key,
    required this.title,
    required this.child,
    this.description,
    this.margin = const EdgeInsets.symmetric(vertical: 8),
  });

  final String title;
  final String? description;
  final Widget child;
  final EdgeInsets margin;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Card(
      margin: margin,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text(title, style: theme.textTheme.titleMedium),
            if (description != null && description!.isNotEmpty) ...<Widget>[
              const SizedBox(height: 2),
              Text(description!, style: theme.textTheme.bodySmall),
            ],
            const SizedBox(height: 12),
            child,
          ],
        ),
      ),
    );
  }
}

/// One on/off row with a label and a short description.
class OnboardingToggleRow extends StatelessWidget {
  const OnboardingToggleRow({
    super.key,
    required this.label,
    required this.value,
    required this.onChanged,
    this.description,
  });

  final String label;
  final String? description;
  final bool value;
  final ValueChanged<bool> onChanged;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Row(
      children: <Widget>[
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              Text(label, style: theme.textTheme.bodyLarge),
              if (description != null && description!.isNotEmpty)
                Text(description!, style: theme.textTheme.bodySmall),
            ],
          ),
        ),
        Switch(value: value, onChanged: onChanged),
      ],
    );
  }
}

/// One selectable chip in a wrapping choice group.
class OnboardingChoiceChip extends StatelessWidget {
  const OnboardingChoiceChip({
    super.key,
    required this.label,
    required this.selected,
    required this.onSelected,
  });

  final String label;
  final bool selected;
  final VoidCallback onSelected;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
      child: ChoiceChip(
        label: Text(label),
        selected: selected,
        onSelected: (_) => onSelected(),
      ),
    );
  }
}

/// A labelled text field bound to a draft string field.
class OnboardingTextField extends StatelessWidget {
  const OnboardingTextField({
    super.key,
    required this.label,
    required this.initialValue,
    required this.onChanged,
    this.placeholder,
    this.help,
    this.maxLines = 1,
  });

  final String label;
  final String initialValue;
  final ValueChanged<String> onChanged;
  final String? placeholder;
  final String? help;
  final int maxLines;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        Text(label, style: theme.textTheme.titleSmall),
        const SizedBox(height: 4),
        TextFormField(
          initialValue: initialValue,
          maxLines: maxLines,
          decoration: InputDecoration(
            hintText: placeholder,
            helperText: help,
            border: const OutlineInputBorder(),
          ),
          onChanged: onChanged,
        ),
      ],
    );
  }
}

/// A labelled dropdown bound to a draft string field.
class OnboardingDropdown extends StatelessWidget {
  const OnboardingDropdown({
    super.key,
    required this.label,
    required this.value,
    required this.options,
    required this.onChanged,
    this.placeholder,
  });

  final String label;
  final String? value;
  final List<({String value, String label})> options;
  final ValueChanged<String?> onChanged;
  final String? placeholder;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        Text(label, style: theme.textTheme.titleSmall),
        const SizedBox(height: 4),
        DropdownButtonFormField<String?>(
          initialValue: value,
          isExpanded: true,
          decoration: const InputDecoration(border: OutlineInputBorder()),
          hint: placeholder == null ? null : Text(placeholder!),
          items: <DropdownMenuItem<String?>>[
            for (final option in options)
              DropdownMenuItem<String?>(
                value: option.value,
                child: Text(option.label),
              ),
          ],
          onChanged: onChanged,
        ),
      ],
    );
  }
}

/// The footer every step shares: Back / Continue, or Back / Launch on the
/// finale. [onNext] is `null` on the last step, which shows the launch action.
class OnboardingStepFooter extends StatelessWidget {
  const OnboardingStepFooter({
    super.key,
    required this.onPrevious,
    required this.onNext,
    this.nextLabel,
    this.launch = false,
    this.busy = false,
  });

  final VoidCallback? onPrevious;
  final VoidCallback? onNext;
  final String? nextLabel;
  final bool launch;
  final bool busy;

  @override
  Widget build(BuildContext context) {
    const strings = OnboardingStrings.instance;
    final next =
        nextLabel ??
        (launch ? strings.stepsFinaleLaunchButton : strings.shellNext);
    return Padding(
      padding: const EdgeInsets.only(top: 16),
      child: Row(
        mainAxisAlignment: MainAxisAlignment.spaceBetween,
        children: <Widget>[
          if (onPrevious != null)
            TextButton.icon(
              onPressed: onPrevious,
              icon: const Icon(Icons.arrow_back),
              label: Text(strings.shellPrevious),
            )
          else
            const SizedBox.shrink(),
          FilledButton(
            onPressed: busy ? null : onNext,
            child: busy
                ? const SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : Text(next),
          ),
        ],
      ),
    );
  }
}
