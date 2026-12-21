export function Icon({ name, size = 16 }: { name: string; size?: number }) {
  const common = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.7,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
  };
  switch (name) {
    case "files":
      return <svg {...common}><path d="M4 5.5A1.5 1.5 0 0 1 5.5 4H10l2 2h6.5A1.5 1.5 0 0 1 20 7.5v10A1.5 1.5 0 0 1 18.5 19h-13A1.5 1.5 0 0 1 4 17.5z" /></svg>;
    case "debug":
      return <svg {...common}><path d="M8 4.5 10 3h4l2 1.5" /><rect x="7" y="7" width="10" height="11" rx="5" /><path d="M12 12v6M9 12h6M4.5 10.5 7 12M19.5 10.5 17 12M5 16l2.5-1.5M19 16l-2.5-1.5" /></svg>;
    case "terminal":
      return <svg {...common}><rect x="3" y="4" width="18" height="16" rx="2" /><path d="m7 9 3 3-3 3M12.5 15H17" /></svg>;
    case "folder":
      return <svg {...common}><path d="M3.5 6.5A1.5 1.5 0 0 1 5 5h4l2 2h8a1.5 1.5 0 0 1 1.5 1.5v9A1.5 1.5 0 0 1 19 19H5a1.5 1.5 0 0 1-1.5-1.5z" /></svg>;
    case "file":
      return <svg {...common}><path d="M6 3.5h7l5 5V20a.5.5 0 0 1-.5.5h-11A.5.5 0 0 1 6 20z" /><path d="M13 3.5V9h5" /></svg>;
    case "binary":
      return <svg {...common}><rect x="4" y="4" width="16" height="16" rx="2" /><path d="M8 9h3v6H8zM13 9h3v6h-3z" /></svg>;
    case "chevron":
      return <svg {...common}><path d="m9 6 6 6-6 6" /></svg>;
    case "play":
      return <svg {...common}><path d="M8 5.5v13l10-6.5z" /></svg>;
    case "continue":
      return <svg {...common}><path d="M6 6v12" /><path d="M10 5.5v13l10-6.5z" /></svg>;
    case "pause":
      return <svg {...common}><path d="M8 5v14M16 5v14" /></svg>;
    case "step":
      return <svg {...common}><path d="M6 6v12M10 12h6M15 8l4 4-4 4" /></svg>;
    case "stop":
      return <svg {...common}><rect x="6" y="6" width="12" height="12" rx="1.5" /></svg>;
    case "restart":
      return <svg {...common}><path d="M4 12a8 8 0 1 0 2.3-5.6M4 5v5h5" /></svg>;
    case "build":
      return <svg {...common}><path d="m4 20 10-10M14 4l6 6M12 6l2-2 6 6-2 2M6 14l4 4-2 2-4-4z" /></svg>;
    case "close":
      return <svg {...common}><path d="m7 7 10 10M17 7 7 17" /></svg>;
    case "plus":
      return <svg {...common}><path d="M12 5v14M5 12h14" /></svg>;
    case "chip":
      return <svg {...common}><rect x="7" y="7" width="10" height="10" rx="2" /><path d="M9 3v4M12 3v4M15 3v4M9 17v4M12 17v4M15 17v4M3 9h4M3 12h4M3 15h4M17 9h4M17 12h4M17 15h4" /></svg>;
    case "search":
      return <svg {...common}><circle cx="11" cy="11" r="6" /><path d="m16 16 4 4" /></svg>;
    default:
      return <svg {...common}><circle cx="12" cy="12" r="8" /></svg>;
  }
}
