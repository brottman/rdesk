import { useState } from "react";
import { Check, Copy } from "lucide-react";
import { copyText } from "../lib/clipboard";

export function CopyButton({
  value,
  label = "Copy",
  onCopied,
  className = "",
}: {
  value: string;
  label?: string;
  onCopied?: () => void;
  className?: string;
}) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      className={`icon-button ${className}`}
      title={label}
      aria-label={label}
      onClick={async () => {
        if (await copyText(value)) {
          setCopied(true);
          onCopied?.();
          window.setTimeout(() => setCopied(false), 1400);
        }
      }}
    >
      {copied ? <Check size={16} className="ok" /> : <Copy size={16} />}
    </button>
  );
}
