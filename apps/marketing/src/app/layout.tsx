import type { Metadata, Viewport } from "next";
import { JetBrains_Mono, Plus_Jakarta_Sans } from "next/font/google";
import { ThemeProvider } from "@/components/ThemeProvider";
import "./globals.css";

const plusJakartaSans = Plus_Jakarta_Sans({
  subsets: ["latin"],
  variable: "--font-sans",
  weight: ["400", "500", "600", "700", "800"],
  display: "swap",
});

const jetbrainsMono = JetBrains_Mono({
  subsets: ["latin"],
  variable: "--font-mono",
  weight: ["400", "500", "600"],
  display: "swap",
});

export const metadata: Metadata = {
  metadataBase: new URL("https://kingscode.dev"),
  alternates: { canonical: "/" },
  title: "KingsCode — The native desktop workspace for AI coding agents",
  description:
    "Run Claude Code, Codex, Antigravity, OpenCode, and any local ACP agent in isolated Git worktrees. Built with a fast Rust daemon and native Tauri v2 shell.",
  icons: {
    icon: [
      { url: "/favicon.svg", type: "image/svg+xml" },
      { url: "/favicon.ico" },
      { url: "/favicon-32x32.png", sizes: "32x32", type: "image/png" },
    ],
    apple: [{ url: "/apple-touch-icon.png", sizes: "180x180" }],
  },
  openGraph: {
    title: "KingsCode — The native desktop workspace for AI coding agents",
    description:
      "Local-first Rust + Tauri v2 control plane for Claude Code, Codex, Antigravity, OpenCode, and any ACP agent.",
    type: "website",
    url: "https://kingscode.dev",
    siteName: "KingsCode",
  },
};

export const viewport: Viewport = {
  themeColor: [
    { media: "(prefers-color-scheme: light)", color: "#F6F5F1" },
    { media: "(prefers-color-scheme: dark)", color: "#0C0C0E" },
  ],
};

// Prevents flash of wrong theme on reload when user previously toggled Dark mode.
const THEME_BOOT_SCRIPT = `
(function(){
  try {
    var saved = localStorage.getItem('kingscode-marketing-theme');
    if (saved === 'dark') {
      document.documentElement.classList.add('dark');
      document.documentElement.style.colorScheme = 'dark';
    } else {
      document.documentElement.classList.remove('dark');
      document.documentElement.style.colorScheme = 'light';
    }
  } catch (e) {}
})();
`;

export default function RootLayout({
  children,
}: Readonly<{
  children: React.ReactNode;
}>) {
  return (
    <html
      lang="en"
      suppressHydrationWarning
      className={`${plusJakartaSans.variable} ${jetbrainsMono.variable} scroll-smooth`}
    >
      <head>
        <script dangerouslySetInnerHTML={{ __html: THEME_BOOT_SCRIPT }} />
      </head>
      <body className="min-h-screen bg-[var(--page-bg)] font-sans text-[var(--text-primary)] antialiased transition-colors duration-300 selection:bg-[var(--accent)]/20 selection:text-[var(--text-primary)]">
        <ThemeProvider>{children}</ThemeProvider>
      </body>
    </html>
  );
}
