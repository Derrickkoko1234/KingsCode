import { expect, it, vi } from "vite-plus/test";
import { render } from "../../../test/render";
import "../../index.css";
import { BotAvatar } from "./BotAvatar";
import { KINGSBOT } from "./botAvatar.logic";

it("keeps a live sidebar canvas across state changes and releases it for a still", async () => {
  await using screen = await render(
    <BotAvatar avatar={KINGSBOT} mood="working" size="xs" className="size-8" />,
  );
  const canvas = () => screen.container.querySelector("canvas");
  await vi.waitFor(() => expect(canvas()?.dataset.ready).toBe("true"), { timeout: 12000 });
  const original = canvas();
  expect(original?.clientWidth).toBe(32);
  expect(screen.container.querySelector("img")?.clientWidth).toBe(0);
  await screen.rerender(<BotAvatar avatar={KINGSBOT} mood="paused" size="xs" className="size-8" />);
  expect(canvas()).toBe(original);
  expect(screen.container.querySelector("[data-mood=paused]")).not.toBeNull();
  await screen.rerender(<BotAvatar avatar={KINGSBOT} still />);
  expect(canvas()).toBeNull();
  expect(screen.container.querySelector("img")?.clientWidth).toBeGreaterThan(0);
});

it("releases simultaneous GPU sessions when leaving a multi-bot view", async () => {
  await using screen = await render(
    <>
      <BotAvatar avatar={KINGSBOT} size="xl" />
      <BotAvatar avatar={KINGSBOT} size="md" mood="paused" />
    </>,
  );
  await vi.waitFor(
    () => expect(screen.container.querySelectorAll('canvas[data-ready="true"]')).toHaveLength(2),
    { timeout: 18000 },
  );
  await screen.unmount();
}, 22000);
