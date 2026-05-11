import { BrowserRouter, Navigate, Route, Routes } from "react-router-dom";
import { SiteLayout } from "./layout/SiteLayout";
import IntroPage from "./pages/IntroPage";
import MarketsPage from "./pages/MarketsPage";
import TokensPage from "./pages/TokensPage";
import VaultsPage from "./pages/VaultsPage";

export function App() {
  return (
    <BrowserRouter>
      <Routes>
        <Route element={<SiteLayout />}>
          <Route path="/" element={<IntroPage />} />
          <Route path="/markets" element={<MarketsPage />} />
          <Route path="/tokens" element={<TokensPage />} />
          <Route path="/vaults" element={<VaultsPage />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Route>
      </Routes>
    </BrowserRouter>
  );
}
