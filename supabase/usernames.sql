-- Benzersiz kullanıcı adları ("gerçek ad").
-- Her hesabın en fazla bir kullanıcı adı olur, her kullanıcı adı yalnızca bir
-- hesaba ait olur (büyük/küçük harf farkı gözetilmez). Takma ad (arkadaşların
-- gördüğü ad) profiles.name olarak kalır ve benzersiz olmak zorunda değildir.
--
-- Tabloya doğrudan yazma yoktur: kullanıcı adı yalnızca claim_username() ile
-- alınır (biçim denetimi + atomik benzersizlik). Kişi yalnızca kendi satırını
-- okuyabilir; başkasının adının alınıp alınmadığını username_available() söyler.

create table if not exists public.usernames (
  username_lower text primary key,
  username       text not null,
  user_id        uuid not null unique references auth.users(id) on delete cascade,
  created_at     timestamptz not null default now(),
  constraint usernames_format check (username ~ '^[A-Za-z0-9_.]{3,20}$'),
  constraint usernames_lower_match check (username_lower = lower(username))
);

alter table public.usernames enable row level security;

drop policy if exists "Kendi kullanıcı adını görebilir" on public.usernames;
create policy "Kendi kullanıcı adını görebilir" on public.usernames
  for select to authenticated
  using ((select auth.uid()) = user_id);

revoke insert, update, delete, truncate, references, trigger on public.usernames from anon, authenticated;
revoke select on public.usernames from anon;

-- Kullanılabilir mi? (biçim geçersizse de false)
create or replace function public.username_available(p_name text)
returns boolean
language sql
stable
security definer
set search_path = public
as $$
  select coalesce(trim(p_name), '') ~ '^[A-Za-z0-9_.]{3,20}$'
     and not exists (select 1 from public.usernames where username_lower = lower(trim(p_name)));
$$;

-- Oturumdaki kullanıcı için kullanıcı adı al.
-- Dönüş: 'ok' | 'taken' | 'invalid' | 'already' | 'auth'
create or replace function public.claim_username(p_name text)
returns text
language plpgsql
volatile
security definer
set search_path = public
as $$
declare
  v_uid  uuid := auth.uid();
  v_name text := trim(coalesce(p_name, ''));
begin
  if v_uid is null then
    return 'auth';
  end if;
  if v_name !~ '^[A-Za-z0-9_.]{3,20}$' then
    return 'invalid';
  end if;
  if exists (select 1 from public.usernames where user_id = v_uid) then
    return 'already';
  end if;
  begin
    insert into public.usernames (username_lower, username, user_id)
    values (lower(v_name), v_name, v_uid);
  exception when unique_violation then
    -- Aynı anda iki istek: ya ad başkasınca alındı ya da bu kullanıcı zaten aldı.
    if exists (select 1 from public.usernames where user_id = v_uid) then
      return 'already';
    end if;
    return 'taken';
  end;
  return 'ok';
end;
$$;

revoke all on function public.username_available(text) from public;
revoke all on function public.claim_username(text) from public;
-- Supabase anon rolüne doğrudan yetki verir; "from public" bunu kapatmaz.
revoke execute on function public.username_available(text) from anon;
revoke execute on function public.claim_username(text) from anon;
grant execute on function public.username_available(text) to authenticated;
grant execute on function public.claim_username(text) to authenticated;
