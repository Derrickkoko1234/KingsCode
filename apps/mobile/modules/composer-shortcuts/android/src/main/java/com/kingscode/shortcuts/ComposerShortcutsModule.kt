// Intercept hardware chords before the focused multiline input inserts a newline.
package com.kingscode.shortcuts

import android.content.Context
import android.view.KeyEvent
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView

class ComposerShortcutsModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("ComposerShortcuts")
    View(ComposerShortcutsView::class) {
      Events("onShortcut")
    }
  }
}

class ComposerShortcutsView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  private val onShortcut by EventDispatcher()

  override fun dispatchKeyEvent(event: KeyEvent): Boolean {
    val primary = if (event.isMetaPressed) KeyEvent.META_META_ON else KeyEvent.META_CTRL_ON
    val action = when (event.keyCode) {
      KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> when {
        event.hasModifiers(primary) -> "send"
        event.hasModifiers(primary or KeyEvent.META_SHIFT_ON) -> "queue"
        else -> null
      }
      KeyEvent.KEYCODE_N -> if (event.hasModifiers(primary)) "newThread" else null
      KeyEvent.KEYCODE_ESCAPE -> if (event.hasNoModifiers()) "dismiss" else null
      else -> null
    } ?: return super.dispatchKeyEvent(event)

    if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
      onShortcut(mapOf("action" to action))
    }
    return true
  }
}
