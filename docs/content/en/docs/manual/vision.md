---
title: Vision & Screen Perception
description: Send an image in chat or try the temporary, on-device screen awareness preview on a supported Wayland desktop.
---

# Vision & Screen Perception

## Send an image in chat

Attach a photo or screenshot to a message. When you send it, the selected chat
provider may process the image. Check for private details first. Attaching an
image does not let Anima watch your desktop.

## Try screen awareness in the Rune preview

On a supported Linux Wayland desktop, open **Screen** in companion setup.
Saving **Screen interest** does not give Anima access. The preview uses window
metadata, not screenshots. It runs on this device without an AI model or a
network request.

**Before allowing access, close private, password and banking windows.**
The desktop may not mark private windows, and filters can miss sensitive content.

1. Choose **Review access**. To skip particular apps or titles, enter one keyword
   per line under **Privacy exclusions**. Matching ignores case. These keywords
   are not saved.
2. Choose **Allow listing** only if you accept that Wayland can share display
   details and metadata for **all windows, including their titles**. This can
   continue while you choose a source, wait or preview. Anima filters titles
   locally and does not display or save them. Choosing a source limits what
   Anima shows you, not what your desktop shares.
3. Listing takes up to 10 seconds. Choose a display or an eligible application
   window and press **Start** within 60 seconds of listing. Selecting alone does
   not start the preview. Only recognized apps appear. A window must have a
   unique app label to be individually selectable.
4. Check the app name next to **Active**. This follows the window your desktop
   marks active, which may differ from keyboard focus. **Waiting** means there
   is no eligible active match yet. The preview ends five minutes after Start,
   including time spent waiting.

**Pause** or **Stop** ends access. Pause before hiding Anima: some desktops do
not report when a window is hidden. Leaving the step, editing exclusions or a
reported hide also ends access. **Resume** returns to review. Allow listing
again, choose a source and press Start to resume.

**No eligible sources** can appear even with open windows. **Permission needed**
means access was refused. An unsupported desktop or lost connection is a
separate issue. You can continue setup without using the preview.

The Flutter release uses different screen and presence controls. These preview
steps apply only to Rune.