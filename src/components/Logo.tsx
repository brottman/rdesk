export function Logo({ size = 34 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 64 64"
      role="img"
      aria-label="Rottman Desk logo"
    >
      <defs>
        <linearGradient id="td-logo-grad" x1="0" y1="0" x2="1" y2="1">
          <stop offset="0" stopColor="#1a8cff" />
          <stop offset="1" stopColor="#0050c8" />
        </linearGradient>
      </defs>
      <rect x="2" y="2" width="60" height="60" rx="16" fill="url(#td-logo-grad)" />
      <rect
        x="14"
        y="17"
        width="36"
        height="25"
        rx="4"
        fill="none"
        stroke="#fff"
        strokeWidth="3.2"
      />
      <path
        d="M27 49h10M32 42v7"
        fill="none"
        stroke="#fff"
        strokeWidth="3.2"
        strokeLinecap="round"
      />
      <circle cx="32" cy="29.5" r="5.2" fill="#fff" />
      <circle cx="32" cy="29.5" r="2.2" fill="#0071ff" />
    </svg>
  );
}
