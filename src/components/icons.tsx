import React from "react";

type IconProps = { size?: number; className?: string };

function Svg({
  size = 16,
  className,
  children,
}: IconProps & { children: React.ReactNode }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 20 20"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
      aria-hidden="true"
    >
      {children}
    </svg>
  );
}

export const UsersIcon = (p: IconProps) => (
  <Svg {...p}>
    <circle cx="7.5" cy="7" r="2.7" />
    <path d="M2.8 16c.4-2.6 2.3-4 4.7-4s4.3 1.4 4.7 4" />
    <path d="M13.2 5.2a2.4 2.4 0 0 1 0 4.6M14.6 12.3c1.4.4 2.3 1.6 2.6 3.2" />
  </Svg>
);

export const SwapIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M4 7h12M12.5 3.8 15.8 7l-3.3 3.2" />
    <path d="M16 13H4M7.5 9.8 4.2 13l3.3 3.2" />
  </Svg>
);

export const SettingsIcon = (p: IconProps) => (
  <Svg {...p}>
    <circle cx="10" cy="10" r="2.6" />
    <path d="M10 2.6v1.9M10 15.5v1.9M2.6 10h1.9M15.5 10h1.9M4.8 4.8l1.3 1.3M13.9 13.9l1.3 1.3M15.2 4.8l-1.3 1.3M6.1 13.9l-1.3 1.3" />
  </Svg>
);

export const DownloadIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M10 3v9M6.4 8.6 10 12.2l3.6-3.6" />
    <path d="M3.8 14.4v1.4c0 .6.4 1 1 1h10.4c.6 0 1-.4 1-1v-1.4" />
  </Svg>
);

export const SparklesIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M10 2.8 11.7 7l4.2 1.7-4.2 1.7L10 14.6l-1.7-4.2L4.1 8.7 8.3 7 10 2.8Z" />
    <path d="M15.4 13.2l.7 1.7 1.7.7-1.7.7-.7 1.7-.7-1.7-1.7-.7 1.7-.7.7-1.7Z" />
  </Svg>
);

export const ModelIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M10 2.8 17 6.6v6.8L10 17.2 3 13.4V6.6L10 2.8Z" />
    <path d="M3 6.6 10 10.4l7-3.8M10 10.4v6.8" />
  </Svg>
);

export const PlusIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M10 4.2v11.6M4.2 10h11.6" />
  </Svg>
);

export const CloseIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M5.2 5.2l9.6 9.6M14.8 5.2l-9.6 9.6" />
  </Svg>
);

export const ChatIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M3.4 5.4c0-.9.7-1.6 1.6-1.6h10c.9 0 1.6.7 1.6 1.6v6.4c0 .9-.7 1.6-1.6 1.6H9.3l-3.5 3.1v-3.1h-.8c-.9 0-1.6-.7-1.6-1.6V5.4Z" />
    <path d="M6.8 7.7h6.4M6.8 10.3h4" />
  </Svg>
);

export const FolderIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M2.8 6.2c0-.9.7-1.6 1.6-1.6h3.1l1.6 1.8h6.5c.9 0 1.6.7 1.6 1.6v6.2c0 .9-.7 1.6-1.6 1.6H4.4c-.9 0-1.6-.7-1.6-1.6V6.2Z" />
  </Svg>
);

export const ChecklistIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M8.4 5.6h8.2M8.4 10h8.2M8.4 14.4h8.2" />
    <path d="M2.9 5.4l1.3 1.3 2.2-2.4M2.9 9.9l1.3 1.3 2.2-2.4M2.9 14.3l1.3 1.3 2.2-2.4" />
  </Svg>
);

export const PinIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M12.4 3.6 16.4 7.6l-1.6.9-2.2 2.2-.4 2.9-1.2 1.2-3.1-3.1-4.3 4.3-1-1 4.3-4.3-3.1-3.1 1.2-1.2 2.9-.4 2.2-2.2.9-1.6Z" />
  </Svg>
);

export const MergeIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M4 4v2.4c0 2.2 1.8 4 4 4h4c2.2 0 4 1.8 4 4V17" />
    <path d="M16 4v2.4c0 2.2-1.8 4-4 4" />
    <path d="M13.4 14.4 16 17l2.6-2.6" />
  </Svg>
);

export const CopyIcon = (p: IconProps) => (
  <Svg {...p}>
    <rect x="7" y="7" width="9" height="9" rx="2" />
    <path d="M13 7V5.6c0-.9-.7-1.6-1.6-1.6H5.6C4.7 4 4 4.7 4 5.6v5.8C4 12.3 4.7 13 5.6 13H7" />
  </Svg>
);

export const MoreIcon = (p: IconProps) => (
  <Svg {...p}>
    <circle cx="4.5" cy="10" r="1.1" fill="currentColor" />
    <circle cx="10" cy="10" r="1.1" fill="currentColor" />
    <circle cx="15.5" cy="10" r="1.1" fill="currentColor" />
  </Svg>
);

export const ExternalIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M11 4h5v5M16 4l-7.5 7.5" />
    <path d="M15.5 11.5V15a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1H9" />
  </Svg>
);

export const RefreshIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M16 10a6 6 0 1 1-1.8-4.3" />
    <path d="M16 3.8v3.4h-3.4" />
  </Svg>
);

export const CheckCircleIcon = (p: IconProps) => (
  <Svg {...p}>
    <circle cx="10" cy="10" r="7.2" />
    <path d="M6.8 10.2l2.2 2.2 4.2-4.5" />
  </Svg>
);

export const TrashIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M4 6h12M8 6V4.4c0-.5.4-.9.9-.9h2.2c.5 0 .9.4.9.9V6" />
    <path d="M5.6 6l.7 9.6c0 .8.7 1.4 1.5 1.4h4.4c.8 0 1.5-.6 1.5-1.4L14.4 6M8.4 9v5M11.6 9v5" />
  </Svg>
);

export const ScanIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M3.5 6.8V5.2c0-.9.8-1.7 1.7-1.7h1.6M12.2 3.5h2.1c.9 0 1.7.8 1.7 1.7v1.6M16.5 13.2v1.6c0 .9-.8 1.7-1.7 1.7h-1.6M7 16.5H4.8c-.9 0-1.3-.8-1.3-1.7v-1.6" />
    <path d="M6.5 7v6M9 7v6M11.5 7v6M14 7v6" />
  </Svg>
);

export const CaptureIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M10 3.2v7.4M7 7.8l3 3 3-3" />
    <path d="M3.6 12.6v2.2c0 .8.7 1.5 1.5 1.5h9.8c.8 0 1.5-.7 1.5-1.5v-2.2" />
  </Svg>
);

export const GlobeIcon = (p: IconProps) => (
  <Svg {...p}>
    <circle cx="10" cy="10" r="7.2" />
    <path d="M2.8 10h14.4M10 2.8c2 2 3 4.5 3 7.2s-1 5.2-3 7.2c-2-2-3-4.5-3-7.2s1-5.2 3-7.2Z" />
  </Svg>
);

export const ShieldIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M10 2.6 16 4.8v4.6c0 3.7-2.5 6.4-6 8-3.5-1.6-6-4.3-6-8V4.8L10 2.6Z" />
    <path d="M7.3 10l2 2 3.4-3.7" />
  </Svg>
);

export const PaletteIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M10 2.8a7.2 7.2 0 1 0 0 14.4c1.2 0 1.8-.8 1.8-1.7 0-.5-.2-.9-.2-1.4 0-.8.7-1.4 1.5-1.4h1.3c1.5 0 2.8-1 2.8-3.2C17.2 5.8 14 2.8 10 2.8Z" />
    <circle cx="6.2" cy="10.2" r="1" fill="currentColor" stroke="none" />
    <circle cx="7.8" cy="6.6" r="1" fill="currentColor" stroke="none" />
    <circle cx="11.8" cy="5.8" r="1" fill="currentColor" stroke="none" />
  </Svg>
);

export const DatabaseIcon = (p: IconProps) => (
  <Svg {...p}>
    <ellipse cx="10" cy="5" rx="6" ry="2.4" />
    <path d="M4 5v4.6c0 1.3 2.7 2.4 6 2.4s6-1.1 6-2.4V5M4 9.6V14c0 1.3 2.7 2.4 6 2.4s6-1.1 6-2.4V9.6" />
  </Svg>
);

export const InfoIconCircle = (p: IconProps) => (
  <Svg {...p}>
    <circle cx="10" cy="10" r="7.2" />
    <path d="M10 9v4.4" />
    <circle cx="10" cy="6.4" r="0.9" fill="currentColor" stroke="none" />
  </Svg>
);

export const ChevronDownIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M5.5 8l4.5 4.5L14.5 8" />
  </Svg>
);

export const ChevronRightIcon = (p: IconProps) => (
  <Svg {...p}>
    <path d="M8 5.5 12.5 10 8 14.5" />
  </Svg>
);

export const SpinnerIcon = ({ size = 16, className }: IconProps) => (
  <svg
    width={size}
    height={size}
    viewBox="0 0 20 20"
    fill="none"
    className={className}
    aria-hidden="true"
  >
    <circle cx="10" cy="10" r="7" stroke="currentColor" strokeOpacity="0.2" strokeWidth="2" />
    <path
      d="M17 10a7 7 0 0 0-7-7"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
    />
  </svg>
);
