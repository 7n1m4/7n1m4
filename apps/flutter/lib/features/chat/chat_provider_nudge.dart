// SPDX-License-Identifier: MIT

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import '../providers/provider_policy.dart';

/// True while chat is not fully configured: a provider AND a model must both
/// be selected (mirrors the Vue `consciousness.configured` predicate). Pure so
/// it can be tested without a widget tree or daemon.
bool shouldShowProviderNudge(String provider, String model) =>
    provider.trim().isEmpty || model.trim().isEmpty || isRetiredProvider(provider);

/// Read-only hint shown above the chat context bar until both a provider and
/// a model are selected. Issues no RPC and assumes no navigation:
/// [onOpenSettings] is optional, so the embedding surface decides where
/// "settings" lives.
class ChatProviderNudge extends StatelessWidget {
  const ChatProviderNudge({
    super.key,
    required this.provider,
    required this.model,
    this.onOpenSettings,
  });

  /// Daemon-owned active provider id (empty = not selected).
  final String provider;

  /// Daemon-owned active model id (empty = provider default).
  final String model;

  /// Optional hook for the "open settings" action; null makes it inert.
  final VoidCallback? onOpenSettings;

  @override
  Widget build(BuildContext context) {
    if (!shouldShowProviderNudge(provider, model)) {
      return const SizedBox.shrink();
    }
    return Padding(
      key: const Key('chat-provider-nudge'),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
      child: Row(
        children: <Widget>[
          const Expanded(child: Text('No chat provider configured')),
          TextButton(
            key: const Key('chat-provider-nudge-open-settings'),
            onPressed: onOpenSettings,
            child: const Text('Open settings'),
          ),
        ],
      ),
    );
  }
}
