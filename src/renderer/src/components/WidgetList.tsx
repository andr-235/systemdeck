import type { ReactNode } from 'react';

type WidgetListProps<T> = {
  items: T[];
  getKey: (item: T) => string;
  renderItem: (item: T) => ReactNode;
};

const listStyle: React.CSSProperties = {
  margin: 0,
  padding: 0,
  listStyle: 'none',
  display: 'flex',
  flexDirection: 'column',
  gap: 8,
};

const itemStyle: React.CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  gap: 2,
};

/** Общий список виджета: единые отступы и колонка для элементов. */
function WidgetList<T>({ items, getKey, renderItem }: WidgetListProps<T>): React.JSX.Element {
  return (
    <ul style={listStyle}>
      {items.map((item) => (
        <li key={getKey(item)} style={itemStyle}>
          {renderItem(item)}
        </li>
      ))}
    </ul>
  );
}

export default WidgetList;
