# Read-only health check. Missing metrics are empty, never synthesized as zero.
export LC_ALL=C
metric() { printf 'RFM\t%s\t%s\n' "$1" "$2"; }
case "$(uname -s)" in
  Darwin)
    metric os macos
    metric boot_id "$(sysctl -n kern.bootsessionuuid 2>/dev/null)"
    metric os_version "$(sw_vers -productVersion 2>/dev/null)"
    metric cores "$(sysctl -n hw.logicalcpu 2>/dev/null)"
    metric memory_total "$(sysctl -n hw.memsize 2>/dev/null)"
    metric memory_available "$(vm_stat 2>/dev/null | awk '
      /page size of/ { for(i=1;i<=NF;i++) if($i=="of") size=$(i+1) }
      /^Pages (free|inactive|speculative):/ { gsub(/\./,"",$NF); pages+=$NF; found=1 }
      END { if(size && found) printf "%.0f",pages*size }')"
    metric load "$(sysctl -n vm.loadavg 2>/dev/null | tr -d '{}')"
    boot="$(sysctl -n kern.boottime 2>/dev/null | awk '{gsub(/,/,"",$4); print $4}')"
    metric uptime "$(awk -v now="$(date +%s)" -v boot="$boot" 'BEGIN {if(boot ~ /^[0-9]+$/ && now>=boot) printf "%.0f",now-boot}')"
    metric cpu "$(top -l 2 -s 1 -n 0 2>/dev/null | awk '/^CPU usage:/ { idle=$7; sub(/%/,"",idle); found=1 } END {if(found) printf "%.2f",100-idle}')"
    container_bin="$(command -v container 2>/dev/null)"
    case "$container_bin" in
      /*) [ -x "$container_bin" ] || container_bin= ;;
      *) container_bin= ;;
    esac
    if [ -z "$container_bin" ] && [ -x /usr/local/bin/container ]; then
      container_bin=/usr/local/bin/container
    elif [ -z "$container_bin" ] && [ -x /opt/homebrew/bin/container ]; then
      container_bin=/opt/homebrew/bin/container
    fi
    if [ -z "$container_bin" ]; then
      metric amp_orbs unsupported
    elif amp_stats="$("$container_bin" stats --no-stream --format json 2>/dev/null)"; then
      # JSON whitespace can be folded into one health protocol row.
      metric amp_orbs "$(printf '%s' "$amp_stats" | tr '\r\n' '  ')"
    else
      metric amp_orbs failed
    fi
    ;;
  Linux)
    metric os linux
    metric boot_id "$(cat /proc/sys/kernel/random/boot_id 2>/dev/null)"
    metric os_version "$(awk -F= '$1=="PRETTY_NAME" {v=substr($0,index($0,"=")+1); gsub(/^"|"$/,"",v); print v}' /etc/os-release 2>/dev/null)"
    metric cores "$(getconf _NPROCESSORS_ONLN 2>/dev/null)"
    metric memory_total "$(awk '/^MemTotal:/ {printf "%.0f",$2*1024}' /proc/meminfo 2>/dev/null)"
    metric memory_available "$(awk '/^MemAvailable:/ {printf "%.0f",$2*1024}' /proc/meminfo 2>/dev/null)"
    metric uptime "$(awk '{printf "%.0f",int($1)}' /proc/uptime 2>/dev/null)"
    metric load "$(awk '{print $1,$2,$3}' /proc/loadavg 2>/dev/null)"
    before="$(awk '/^cpu / {total=0; for(i=2;i<=9;i++) total+=$i; printf "%.0f %.0f",total,$5+$6}' /proc/stat 2>/dev/null)"
    sleep 1
    after="$(awk '/^cpu / {total=0; for(i=2;i<=9;i++) total+=$i; printf "%.0f %.0f",total,$5+$6}' /proc/stat 2>/dev/null)"
    metric cpu "$(awk -v before="$before" -v after="$after" 'BEGIN {if(split(before,a)==2 && split(after,b)==2 && b[1]>a[1]) printf "%.2f",100*(1-(b[2]-a[2])/(b[1]-a[1]))}')"
    ;;
  *)
    metric os other
    metric os_version "$(uname -sr)"
    ;;
esac
# df's portable form puts capacity in KiB. Preserve spaces in mount points.
df -Pk / "$HOME" 2>/dev/null | awk 'NR>1 && $2 ~ /^[0-9]+$/ {
  total=$2*1024; free=$4*1024; mount=$6; for(i=7;i<=NF;i++) mount=mount " " $i;
  printf "RFM\tdisk\t%s\t%.0f\t%.0f\n",mount,total,free
}'
printf 'RFM_END\n'
