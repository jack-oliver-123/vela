import { LayoutGroup, motion, useReducedMotion } from 'motion/react';
import * as React from 'react';
import * as TabsPrimitive from '@radix-ui/react-tabs';
import { cn } from '../../lib/utils';

const ActiveTab = React.createContext<string | undefined>(undefined);

export function Tabs({
  value,
  defaultValue,
  onValueChange,
  ...props
}: React.ComponentProps<typeof TabsPrimitive.Root>) {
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
        'glass-track inline-flex max-w-full shrink-0 items-center gap-0.5 overflow-x-auto p-[3px] text-muted-foreground',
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
  const reduceMotion = useReducedMotion();
  return (
    <TabsPrimitive.Trigger
      className={cn(
        'relative isolate inline-flex h-[26px] shrink-0 items-center justify-center gap-1.5 rounded-full px-3 text-[12.5px] font-medium transition-colors duration-150 ease-[var(--ease-out)] hover:text-foreground data-[state=active]:text-foreground',
        className,
      )}
      {...props}
    >
      {active && (
        <motion.span
          layoutId="pill-segment"
          transition={
            reduceMotion
              ? { duration: 0 }
              : { type: 'spring', duration: 0.24, bounce: 0.08 }
          }
          className="glass-thumb absolute inset-0 -z-10"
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
