// Only the composer containing the first responder participates in command lookup.
import ExpoModulesCore
import UIKit

public final class ComposerShortcutsModule: Module {
  public func definition() -> ModuleDefinition {
    Name("ComposerShortcuts")
    View(ComposerShortcutsView.self) {
      Events("onShortcut")
    }
  }
}

final class ComposerShortcutsView: ExpoView {
  let onShortcut = EventDispatcher()

  override var keyCommands: [UIKeyCommand]? {
    [
      command("Send", "\r", .command, #selector(sendMessage)),
      command("Queue Follow-up", "\r", [.command, .shift], #selector(queueMessage)),
      command("New Thread", "n", .command, #selector(newThread)),
      command("Dismiss", UIKeyCommand.inputEscape, [], #selector(dismissComposer))
    ]
  }

  private func command(_ title: String, _ input: String, _ modifiers: UIKeyModifierFlags,
                       _ action: Selector) -> UIKeyCommand {
    let key = UIKeyCommand(input: input, modifierFlags: modifiers, action: action)
    key.discoverabilityTitle = title
    key.wantsPriorityOverSystemBehavior = true
    return key
  }

  @objc private func sendMessage() { onShortcut(["action": "send"]) }
  @objc private func queueMessage() { onShortcut(["action": "queue"]) }
  @objc private func newThread() { onShortcut(["action": "newThread"]) }
  @objc private func dismissComposer() { onShortcut(["action": "dismiss"]) }
}
