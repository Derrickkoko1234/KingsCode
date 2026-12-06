import { cva, type VariantProps } from "class-variance-authority";

import { observeVisibleAnimation } from "~/lib/visibleAnimation";
import { cn } from "~/lib/utils";

const skeletonVariants = cva("bg-muted-foreground/15 motion-safe:visible-animate-skeleton", {
  variants: {
    shape: {
      block: "rounded-sm",
      card: "rounded-lg",
      pill: "rounded-full",
    },
  },
  defaultVariants: { shape: "block" },
});

function Skeleton({
  className,
  shape,
  ...props
}: React.ComponentPropsWithoutRef<"div"> & VariantProps<typeof skeletonVariants>) {
  return (
    <div
      ref={observeVisibleAnimation}
      className={cn(skeletonVariants({ shape }), className)}
      data-slot="skeleton"
      {...props}
    />
  );
}

export { Skeleton };
