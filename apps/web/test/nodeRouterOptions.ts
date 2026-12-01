// TanStack Router decides it is rendering on a server when `document` is undefined, and then makes
// `navigate` and `load` no-ops. Unit tests run in Node and still need real navigation, so state the
// client mode explicitly. An explicit origin keeps the router from reading `window.origin`.
export const nodeRouterOptions = {
  isServer: false,
  origin: "http://localhost",
} as const;
