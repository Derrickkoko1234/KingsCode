import { T, useMessages } from "gt-react";
import { KINGSCODE_SUPPORTS } from "../../kingsCodeFeatures";
import {
  getClientSettings,
  updateClientSettings,
  useClientSettings,
} from "../../hooks/useSettings";
import { MenuCheckboxItem, MenuGroup, MenuGroupLabel, MenuItem, MenuSeparator } from "../ui/menu";
import {
  isDefaultThreadDetailsVisibility,
  resolveThreadDetailsVisibility,
  RESET_THREAD_DETAILS_ITEMS,
  setThreadDetailsItem,
  THREAD_DETAILS_ITEMS,
  type ThreadDetailsItemId,
} from "./threadDetailsItems";

/** Items whose card section KingsCode never shows, so they are not offered as choices. */
export function isThreadDetailsItemOffered(id: ThreadDetailsItemId): boolean {
  switch (id) {
    // No running dev servers are reported to the card.
    case "servers":
      return false;
    case "sideChats":
      return KINGSCODE_SUPPORTS.sideChats;
    case "branch":
    case "gitActions":
    case "changes":
      return KINGSCODE_SUPPORTS.git;
    case "automations":
      return KINGSCODE_SUPPORTS.scheduledTasks;
    case "usage":
      return KINGSCODE_SUPPORTS.usage;
    default:
      return true;
  }
}

/** Menu body that shows and hides thread details items. The card's context menu and Settings share it. */
export function ThreadDetailsItemsMenuItems() {
  const visibility = useClientSettings(resolveThreadDetailsVisibility);
  const m = useMessages();
  return (
    <>
      <MenuGroup>
        <MenuGroupLabel>
          <T>Show in thread details</T>
        </MenuGroupLabel>
        {THREAD_DETAILS_ITEMS.filter((item) => isThreadDetailsItemOffered(item.id)).map((item) => (
          <MenuCheckboxItem
            key={item.id}
            checked={visibility[item.id]}
            onCheckedChange={(checked) =>
              updateClientSettings({
                threadDetailsItems: setThreadDetailsItem(getClientSettings(), item, checked),
              })
            }
          >
            {m(item.label)}
          </MenuCheckboxItem>
        ))}
      </MenuGroup>
      <MenuSeparator />
      <MenuItem
        disabled={isDefaultThreadDetailsVisibility(visibility)}
        onClick={() => updateClientSettings(RESET_THREAD_DETAILS_ITEMS)}
      >
        <T>Reset to default</T>
      </MenuItem>
    </>
  );
}
