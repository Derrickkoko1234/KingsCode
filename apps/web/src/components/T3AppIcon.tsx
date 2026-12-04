import appIconUrl from "~/assets/kingscode-app-icon.svg";

export function T3AppIcon(props: { readonly className?: string }) {
  return <img src={appIconUrl} alt="KingsCode" className={props.className} />;
}
