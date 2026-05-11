import { useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";

const TAGLINE = "Know your risks";

export default function IntroPage() {
  const [typed, setTyped] = useState("");
  const phaseRef = useRef<"type" | "hold" | "erase">("type");
  const nRef = useRef(0);
  const holdRef = useRef(0);
  const holdMax = 30;

  useEffect(() => {
    document.title = "s1gma";
  }, []);

  useEffect(() => {
    const tag = TAGLINE;
    const tickMs = 76;

    const id = window.setInterval(() => {
      const phase = phaseRef.current;
      if (phase === "type") {
        if (nRef.current < tag.length) {
          nRef.current += 1;
          setTyped(tag.slice(0, nRef.current));
        } else {
          phaseRef.current = "hold";
          holdRef.current = holdMax;
        }
      } else if (phase === "hold") {
        holdRef.current -= 1;
        if (holdRef.current <= 0) {
          phaseRef.current = "erase";
        }
      } else {
        if (nRef.current > 0) {
          nRef.current -= 1;
          setTyped(tag.slice(0, nRef.current));
        } else {
          phaseRef.current = "type";
        }
      }
    }, tickMs);

    return () => clearInterval(id);
  }, []);

  return (
    <section className="intro-page">
      <div className="intro-hero">
        <h1 className="s1gma-wordmark mono">s1gma</h1>
        <div className="intro-typewriter-frame mono muted" aria-live="polite">
          <p className="intro-typewriter">{typed}</p>
        </div>
        <div className="intro-cta">
          <Link to="/markets" className="intro-cta-btn mono">
            open markets
          </Link>
          <Link to="/tokens" className="intro-cta-btn mono intro-cta-secondary">
            open tokens
          </Link>
          <Link to="/vaults" className="intro-cta-btn mono intro-cta-secondary">
            open vaults
          </Link>
        </div>
      </div>
      <p className="intro-powered mono muted">Powered by korlabs</p>
    </section>
  );
}
