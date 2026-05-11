import { NavLink, Outlet } from "react-router-dom";

function navCls({ isActive }: { isActive: boolean }): string {
  return `site-nav-link mono${isActive ? " active" : ""}`;
}

export function SiteLayout() {
  return (
    <div className="site-root">
      <header className="site-header">
        <NavLink to="/" className="site-brand mono" end>
          s1gma
        </NavLink>
        <nav className="site-nav" aria-label="Primary">
          <NavLink to="/" className={navCls} end>
            intro
          </NavLink>
          <NavLink to="/markets" className={navCls}>
            markets
          </NavLink>
          <NavLink to="/tokens" className={navCls}>
            tokens
          </NavLink>
          <NavLink to="/vaults" className={navCls}>
            vaults
          </NavLink>
        </nav>
      </header>
      <main className="site-body">
        <Outlet />
      </main>
    </div>
  );
}
