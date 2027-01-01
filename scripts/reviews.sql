-- The reviews on the website, docs/index.html. Walrust itself never talks to this database.
--
-- The website cannot touch the tables. It may only call the four functions at the end:
-- reviews_summary, read_reviews, send_review and delete_review.
--
-- To hide a review: Supabase, Table Editor, public.reviews, tick `hidden`.
-- To take no reviews for a while: Table Editor, schema `private`, table `rules`, untick `open`.

create schema if not exists private;
revoke all on schema private from public, anon, authenticated;

create table public.reviews (
  id bigint generated always as identity primary key,
  name text not null check (char_length(name) between 2 and 40),
  stars smallint not null check (stars between 1 and 5),
  words text not null default '' check (char_length(words) <= 500),
  hidden boolean not null default false,
  written timestamptz not null default now(),
  -- Any change, so that open pages notice it.
  touched timestamptz not null default now(),
  -- A hash of the random number that the browser made up for itself.
  device text not null unique
);
alter table public.reviews enable row level security;
revoke all on public.reviews from public, anon, authenticated;

create function private.touch() returns trigger language plpgsql set search_path = '' as $$
begin
  new.touched := clock_timestamp();
  return new;
end $$;
create trigger touch before update on public.reviews
  for each row execute function private.touch();

-- Who sent something within the last day, as a hash. Only to slow down floods.
create table private.sends (
  sender text not null,
  at timestamptz not null default now()
);
create index on private.sends (at);

create table private.rules (
  only_one boolean primary key default true check (only_one),
  open boolean not null default true,
  salt text not null default gen_random_uuid()::text || gen_random_uuid()::text
);
insert into private.rules default values;

-- Written the way `private.plain` writes them: small letters, no letter twice in a row.
create table private.rude (word text primary key);
insert into private.rude values
  ('anjing'), ('bangsat'), ('babi'), ('kontol'), ('memek'), ('ngentot'), ('entot'), ('jancok'),
  ('jancuk'), ('pepek'), ('tolol'), ('goblok'), ('goblog'), ('bajingan'), ('lonte'), ('ngewe'),
  ('bokep'), ('judol'), ('gacor'), ('togel'), ('maxwin'),
  ('fuck'), ('fucking'), ('fucker'), ('shit'), ('bitch'), ('ashole'), ('cunt'), ('niger'),
  ('niga'), ('fagot'), ('pusy'), ('slut'), ('whore'), ('porn'), ('retard');

alter table private.sends enable row level security;
alter table private.rules enable row level security;
alter table private.rude enable row level security;
revoke all on all tables in schema private from public, anon, authenticated;

-- One line, without signs that cannot be seen or that turn the writing around.
create function private.clean(t text) returns text language sql immutable set search_path = '' as $$
  select btrim(regexp_replace(
    regexp_replace(normalize(coalesce(t, ''), nfkc),
      '[\u00AD\u034F\u061C\u115F\u1160\u17B4\u17B5\u180E\u200B-\u200F\u202A-\u202E\u2060-\u206F\u3164\uFEFF\uFFA0]', '', 'g'),
    '[[:space:][:cntrl:]]+', ' ', 'g'))
$$;

-- "4nj1iing" is "anjing".
create function private.plain(t text) returns text language sql immutable set search_path = '' as $$
  select regexp_replace(translate(lower(t), '01345@$', 'oieasas'), '(.)\1+', '\1', 'g')
$$;

create function private.sender() returns text language plpgsql stable set search_path = '' as $$
declare
  headers json := nullif(current_setting('request.headers', true), '')::json;
  -- Set by Cloudflare in front of Supabase, which a visitor cannot choose.
  ip text := headers ->> 'cf-connecting-ip';
  net inet;
begin
  begin
    net := ip::inet;
  exception when others then
    net := null;
  end;
  -- One home has a whole /64 of IPv6 addresses.
  if family(net) = 6 then
    ip := network(set_masklen(net, 64))::text;
  end if;
  return encode(sha256(convert_to((select salt from private.rules) || coalesce(ip, '?'), 'UTF8')), 'hex');
end $$;

create function private.hashed(device uuid) returns text language sql stable set search_path = '' as $$
  select encode(sha256(convert_to((select salt from private.rules) || device::text, 'UTF8')), 'hex')
$$;

-- `stars` counts those with one star first. `change` is another one whenever anything changed.
create function public.reviews_summary() returns json language sql stable security definer set search_path = '' as $$
  select json_build_object(
    'count', count(*) filter (where not hidden),
    'average', round(avg(stars) filter (where not hidden), 2),
    'stars', json_build_array(
      count(*) filter (where not hidden and stars = 1),
      count(*) filter (where not hidden and stars = 2),
      count(*) filter (where not hidden and stars = 3),
      count(*) filter (where not hidden and stars = 4),
      count(*) filter (where not hidden and stars = 5)),
    'change', count(*) || '-' || coalesce(extract(epoch from max(touched)), 0),
    'open', (select open from private.rules))
  from public.reviews
$$;

-- The newest first; `before` is the id of the last one that is already there.
create function public.read_reviews(before bigint default null, amount int default 12)
returns table (id bigint, name text, stars smallint, words text, written timestamptz)
language sql stable security definer set search_path = '' as $$
  select r.id, r.name, r.stars, r.words, r.written
  from public.reviews r
  where not r.hidden and (read_reviews.before is null or r.id < read_reviews.before)
  order by r.id desc
  limit least(greatest(coalesce(read_reviews.amount, 12), 1), 60)
$$;

-- Returns {"id": …}, or {"problem": …} with a word that the website explains.
-- The same device sending again changes its review.
create function public.send_review(name text, stars int, words text, device uuid)
returns json language plpgsql volatile security definer set search_path = '' as $$
declare
  a_name text := private.clean(send_review.name);
  a_text text := private.clean(send_review.words);
  both_texts text := a_name || ' ' || a_text;
  from_whom text := private.sender();
  whose text := private.hashed(send_review.device);
  the_id bigint;
begin
  if not (select open from private.rules) then
    return json_build_object('problem', 'closed');
  end if;
  if send_review.device is null or send_review.stars is null or send_review.stars not between 1 and 5 then
    return json_build_object('problem', 'stars');
  end if;
  if char_length(a_name) not between 2 and 40 or a_name !~ '[[:alpha:]]' then
    return json_build_object('problem', 'name');
  end if;
  -- Nobody writes as the maker or as WhatsApp.
  if private.plain(a_name) ~ '(walrust|enteng|whatsap|admin|meta$)' then
    return json_build_object('problem', 'taken');
  end if;
  if char_length(a_text) > 500 then
    return json_build_object('problem', 'long');
  end if;
  if replace(lower(both_texts), 'enteng.dev', '') ~
     '(://|www\.|[a-z0-9-]\.(com|net|org|info|biz|id|io|me|co|cc|ly|gg|to|xyz|site|online|shop|store|top|app|dev|link|click|live|vip|club|ru|cn)\M)' then
    return json_build_object('problem', 'link');
  end if;
  if both_texts ~ '(\d[ ().+-]*){9,}' then
    return json_build_object('problem', 'number');
  end if;
  if exists (
    select 1 from private.rude
    where private.plain(both_texts) ~ ('\m' || word || '(nya|lah|mu|ku|s)?\M')
  ) then
    return json_build_object('problem', 'rude');
  end if;

  -- One after the other, or several at once would all find room.
  perform pg_advisory_xact_lock(760926);
  delete from private.sends where at < now() - interval '1 day';
  -- Many phones of one provider share an address, so this is not tight.
  if (select count(*) from private.sends where sender = from_whom) >= 30
     or (select count(*) from private.sends where sender = from_whom and at > now() - interval '1 hour') >= 10 then
    return json_build_object('problem', 'often');
  end if;
  if (select count(*) from private.sends where at > now() - interval '1 hour') >= 200 then
    return json_build_object('problem', 'busy');
  end if;
  insert into private.sends (sender) values (from_whom);

  -- A hidden one stays hidden.
  insert into public.reviews as r (name, stars, words, device)
  values (a_name, send_review.stars, a_text, whose)
  on conflict on constraint reviews_device_key
  do update set name = excluded.name, stars = excluded.stars, words = excluded.words, written = now()
  returning r.id into the_id;
  return json_build_object('id', the_id);
end $$;

-- What is hidden loses its words, but keeps its place: nobody gets around it by starting over.
create function public.delete_review(device uuid) returns json
language plpgsql volatile security definer set search_path = '' as $$
declare
  whose text := private.hashed(delete_review.device);
begin
  delete from public.reviews r where r.device = whose and not r.hidden;
  update public.reviews r set name = '--', words = '' where r.device = whose;
  return json_build_object('id', null);
end $$;

revoke execute on all functions in schema private from public, anon, authenticated;
revoke execute on function public.reviews_summary(), public.read_reviews(bigint, int),
  public.send_review(text, int, text, uuid), public.delete_review(uuid) from public, authenticated;
grant execute on function public.reviews_summary(), public.read_reviews(bigint, int),
  public.send_review(text, int, text, uuid), public.delete_review(uuid) to anon;

-- The hashes of the addresses go after a day also when nobody writes.
create extension if not exists pg_cron;
select cron.schedule('forget-senders', '17 * * * *',
  $$delete from private.sends where at < now() - interval '1 day'$$);
