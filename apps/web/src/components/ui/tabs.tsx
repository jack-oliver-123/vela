import { LayoutGroup, motion } from 'motion/react';
import * as React from 'react';
import * as TabsPrimitive from '@radix-ui/react-tabs';
import { cn } from '../../lib/utils';

const ActiveTab = React.createContext<string | undefined>(undefined);

export function Tabs({ value, defaultValue, onValueChange, ...props }: React.ComponentProps<typeof TabsPrimitive.Root>) {
  const [selected, setSelected] = React.useState(defaultValue);
  const group = React.useId();
  return (
    <LayoutGroup id={group}>
      <ActiveTab.Provider value={value ?? selected}>
        <TabsPrimitive.Root
          {...props}
          value={value ?? selected}
          onValueChange={(next) => {
            if (value === undefined) setSelected(next);
            onValueChange?.(next);
          }}
        />
      </ActiveTab.Provider>
    </LayoutGroup>
  );
}

export function TabsList({
  className,
  ...props
}: React.ComponentProps<typeof TabsPrimitive.List>) {
  return (
    <TabsPrimitive.List
      className={cn(
        'inline-flex max-w-full shrink-0 items-center gap-0.5 overflow-x-auto rounded-[10px] bg-muted p-[3px] text-muted-foreground',
        className,
      )}
      {...props}
    />
  );
}

export function TabsTrigger({
  className,
  children,
  ...props
}: React.ComponentProps<typeof TabsPrimitive.Trigger>) {
  const active = React.useContext(ActiveTab) === props.value;
  return (
    <TabsPrimitive.Trigger
      className={cn(
        'relative isolate inline-flex h-7 shrink-0 items-center justify-center rounded-[7px] px-3 text-[13px] font-medium transition-colors data-[state=active]:text-foreground hover:text-foreground',
        className,
      )}
      {...props}
    >
      {active && (
        <motion.span
          layoutId="segment"
          transition={{ type: 'spring', duration: 0.26, bounce: 0.12 }}
          className="absolute inset-0 -z-10 rounded-[7px] bg-card shadow-segment"
        />
      )}
      {children}
    </TabsPrimitive.Trigger>
  );
}

export function TabsContent({
  className,
  ...props
}: React.ComponentProps<typeof TabsPrimitive.Content>) {
  return (
    <TabsPrimitive.Content
      className={cn('mt-3 min-h-0 flex-1 outline-none', className)}
      {...props}
    />
  );
}
