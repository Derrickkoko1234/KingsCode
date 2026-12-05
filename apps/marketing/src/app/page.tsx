import { AgentHandoffSection } from "@/components/AgentHandoffSection";
import { ArchitectureSection } from "@/components/ArchitectureSection";
import { CapabilitiesBento } from "@/components/CapabilitiesBento";
import { DownloadHub } from "@/components/DownloadHub";
import { Footer } from "@/components/Footer";
import { HeroSection } from "@/components/HeroSection";
import { HowItWorks } from "@/components/HowItWorks";
import { SpotlightTracker } from "@/components/MotionPrimitives";
import { Navbar } from "@/components/Navbar";
import { ProofStrip } from "@/components/ProofStrip";
import { ReleaseProvider } from "@/components/ReleaseProvider";
import { ScrollProgressBar } from "@/components/ScrollProgressBar";
import { StarsProvider } from "@/components/StarsProvider";
import {
  FALLBACK_RELEASE_CATALOG,
  fetchLiveReleaseCatalogFromGitHub,
} from "@/lib/releases";
import { fetchLiveGitHubStars } from "@/lib/stars";

export default async function HomePage() {
  const [liveReleases, liveStars] = await Promise.all([
    fetchLiveReleaseCatalogFromGitHub(),
    fetchLiveGitHubStars(),
  ]);
  const initialReleases = liveReleases ?? FALLBACK_RELEASE_CATALOG;

  return (
    <ReleaseProvider initialReleases={initialReleases}>
      <StarsProvider initialStars={liveStars?.stars ?? null}>
        <div className="min-h-screen bg-[var(--page-bg)] text-[var(--text-primary)] transition-colors duration-300">
          <ScrollProgressBar />
          <SpotlightTracker />
          <Navbar />

          <main>
            <HeroSection />
            <ProofStrip />
            <CapabilitiesBento />
            <HowItWorks />
            <AgentHandoffSection />
            <ArchitectureSection />
            <DownloadHub />
          </main>

          <Footer />
        </div>
      </StarsProvider>
    </ReleaseProvider>
  );
}
