import { Loader2 } from "lucide-react";
export const Spinner = ({ size = 13, className = "" }: { size?: number; className?: string }) => <Loader2 size={size} className={"animate-spin text-accent " + className} />;
