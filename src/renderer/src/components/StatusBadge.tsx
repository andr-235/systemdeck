type StatusBadgeProps = {
  label: string;
};

/** Общий статус-бейдж для страниц хранилища и очистки. */
function StatusBadge({ label }: StatusBadgeProps): React.JSX.Element {
  return (
    <span role="status" aria-label={`Статус: ${label}`} className="sd-status-badge">
      {label}
    </span>
  );
}

export default StatusBadge;
