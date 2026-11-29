export default function Usage({
  label,
  value,
  detail,
}: {
  label: string;
  value: number | null;
  detail?: string;
}) {
  const valid = value !== null && Number.isFinite(value);
  return (
    <section className="system-usage" aria-label={label}>
      <div className="system-usage__heading">
        <span>{label}</span>
        <strong className="mono">
          {valid ? `${Math.round(value)}%` : "—"}
        </strong>
      </div>
      <progress
        aria-label={`${label}使用率`}
        max={100}
        value={valid ? Math.max(0, Math.min(100, value)) : 0}
      />
      {detail && <p className="muted mono">{detail}</p>}
    </section>
  );
}
