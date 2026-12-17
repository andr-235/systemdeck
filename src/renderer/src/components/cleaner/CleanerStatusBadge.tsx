import type { CleanerState } from './useCleaner';
import StatusBadge from '../StatusBadge';

type CleanerStatus = CleanerState['status'];

const STATUS_TEXT: Record<CleanerStatus, string> = {
  idle: 'Ожидание — предпросмотр не запускался',
  scanning: 'Сканирование…',
  ready: 'Готово к очистке',
  cleaning: 'Очистка выполняется…',
  completed: 'Очистка завершена',
  cancelled: 'Очистка отменена',
  failed: 'Ошибка очистки',
};

function CleanerStatusBadge({ status }: { status: CleanerStatus }): React.JSX.Element {
  return <StatusBadge label={STATUS_TEXT[status]} />;
}

export default CleanerStatusBadge;
