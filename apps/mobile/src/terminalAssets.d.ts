// Metro's terminal asset transformer exports the source of these browser files.
declare module "@xterm/xterm/lib/xterm.js" {
  const source: string;
  export default source;
}

declare module "@xterm/xterm/css/xterm.css" {
  const source: string;
  export default source;
}

declare module "@xterm/addon-fit/lib/addon-fit.js" {
  const source: string;
  export default source;
}

declare module "pele/global" {
  const source: string;
  export default source;
}
