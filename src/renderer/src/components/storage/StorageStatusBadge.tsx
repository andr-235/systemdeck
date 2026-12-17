import type { StorageScanState } from '../../useStorageScan';
import StatusBadge from '../StatusBadge';

type ScanStatus = StorageScanState['status'];

const STATUS_TEXT: Record<ScanStatus, string> = {
  idle: 'Ожидание — скан не запускался',
  scanning: 'Сканирование…',
  complete: 'Готово',
  cancelled: 'Отменено',
  failed: 'Ошибка',
};

function StorageStatusBadge({ status }: { status: ScanStatus }): React.JSX.Element {
  return <StatusBadge label={STATUS_TEXT[status]} />;
}

export default StorageStatusBadge;
