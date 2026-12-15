-- Example monthly targets for existing accounts. Preserve user choices and redirects.
DO $$
DECLARE
    u RECORD;
    m RECORD;
    old_id BIGINT;
    new_id BIGINT;
BEGIN
    FOR u IN SELECT id FROM users WHERE NOT is_demo LOOP
        -- 1. Ensure the 7 Budget v5 groups (+ system Income and Transfers) exist with exact colors and order.
        INSERT INTO category_groups (user_id, name, kind, color, sort_order)
        SELECT u.id, g.name, g.kind, g.color, g.sort_order
        FROM (VALUES
            ('Essential living',     'EXPENSE',    '#416dba', 1),
            ('Lifestyle',            'EXPENSE',    '#168b80', 2),
            ('Travel',               'EXPENSE',    '#c18a3a', 3),
            ('Financial charges',    'EXPENSE',    '#78899d', 4),
            ('Business & AI',        'EXPENSE',    '#987ab7', 5),
            ('Family support',       'EXPENSE',    '#b76c82', 6),
            ('Investments & savings','ALLOCATION', '#247c62', 7),
            ('Income',               'INCOME',     '#0c7d47', 8),
            ('Transfers',            'TRANSFER',   '#64748b', 9)
        ) AS g(name, kind, color, sort_order)
        ON CONFLICT (user_id, name) DO UPDATE
            SET kind = EXCLUDED.kind,
                color = EXCLUDED.color,
                sort_order = EXCLUDED.sort_order;

        -- 2. Upsert all 29 Budget v5 items (+ system Income and Transfers).
        INSERT INTO categories (user_id, name, kind, group_id, basis, budget_cents, sort_order)
        SELECT
            u.id,
            c.name,
            c.kind,
            (SELECT cg.id FROM category_groups cg WHERE cg.user_id = u.id AND cg.name = c.group_name),
            'MONTHLY',
            c.budget_cents,
            c.sort_order
        FROM (VALUES
            ('Housing & tenant insurance',     'EXPENSE',    'Essential living',      145000::BIGINT, 1),
            ('Utilities',                      'EXPENSE',    'Essential living',        8000::BIGINT, 2),
            ('Phone & internet',               'EXPENSE',    'Essential living',       9000::BIGINT, 3),
            ('Groceries & Costco',             'EXPENSE',    'Essential living',       41000::BIGINT, 4),
            ('Public transit & fuel',          'EXPENSE',    'Essential living',        12500::BIGINT, 5),
            ('Health & personal care',         'EXPENSE',    'Essential living',       7000::BIGINT, 6),
            ('Restaurants & delivery',         'EXPENSE',    'Lifestyle',              11000::BIGINT, 7),
            ('Shopping & household',           'EXPENSE',    'Lifestyle',              6000::BIGINT, 8),
            ('Uber & rideshare',               'EXPENSE',    'Lifestyle',              3500::BIGINT, 9),
            ('Dance & fitness',                'EXPENSE',    'Lifestyle',              4500::BIGINT, 10),
            ('Entertainment & events',         'EXPENSE',    'Lifestyle',              3000::BIGINT, 11),
            ('Subscriptions & Apple (non-AI)', 'EXPENSE',    'Lifestyle',               2300::BIGINT, 12),
            ('Charity',                        'EXPENSE',    'Lifestyle',               1500::BIGINT, 13),
            ('Lottery',                        'EXPENSE',    'Lifestyle',                  0::BIGINT, 14),
            ('Miscellaneous / unclassified',   'EXPENSE',    'Lifestyle',               4000::BIGINT, 15),
            ('Pet expenses (discontinued)',    'EXPENSE',    'Lifestyle',                  0::BIGINT, 16),
            ('Contingency',                    'EXPENSE',    'Lifestyle',                  5000::BIGINT, 17),
            ('Travel fund',                    'EXPENSE',    'Travel',                 12500::BIGINT, 18),
            ('Credit card protection',         'EXPENSE',    'Financial charges',          0::BIGINT, 19),
            ('Bank account fees',              'EXPENSE',    'Financial charges',          0::BIGINT, 20),
            ('Credit card annual fee',         'EXPENSE',    'Financial charges',        900::BIGINT, 21),
            ('Interest & other fees',          'EXPENSE',    'Financial charges',          0::BIGINT, 22),
            ('AI subscriptions & APIs',        'EXPENSE',    'Business & AI',           2500::BIGINT, 23),
            ('Tools / infrastructure / admin', 'EXPENSE',    'Business & AI',              1000::BIGINT, 24),
            ('Advertising & marketing',        'EXPENSE',    'Business & AI',              0::BIGINT, 25),
            ('Business setup',                 'EXPENSE',    'Business & AI',              0::BIGINT, 26),
            ('Family support',                 'EXPENSE',    'Family support',             5000::BIGINT, 27),
            ('Investments',                    'ALLOCATION', 'Investments & savings',      25000::BIGINT, 28),
            ('Savings',                        'ALLOCATION', 'Investments & savings',      15000::BIGINT, 29),
            ('Income',                         'INCOME',     'Income',                  NULL::BIGINT, 30),
            ('Transfers',                      'TRANSFER',   'Transfers',               NULL::BIGINT, 31)
        ) AS c(name, kind, group_name, budget_cents, sort_order)
        ON CONFLICT (user_id, name) DO UPDATE
            SET kind = EXCLUDED.kind,
                group_id = EXCLUDED.group_id,
                sort_order = EXCLUDED.sort_order,
                budget_cents = CASE
                    WHEN EXCLUDED.kind IN ('INCOME', 'TRANSFER') THEN NULL
                    ELSE COALESCE(categories.budget_cents, EXCLUDED.budget_cents)
                END;

        -- 3. Remap prior default categories onto the Budget v5 items and register auto-categorization redirects.
        FOR m IN
            SELECT * FROM (VALUES
                ('Housing and bills', 'Housing & tenant insurance'),
                ('Groceries',         'Groceries & Costco'),
                ('Transport',         'Public transit & fuel'),
                ('Health',            'Health & personal care'),
                ('Personal care',     'Health & personal care'),
                ('Dining',            'Restaurants & delivery'),
                ('Food delivery',     'Restaurants & delivery'),
                ('Shopping',          'Shopping & household'),
                ('Fitness',           'Dance & fitness'),
                ('Entertainment',     'Entertainment & events'),
                ('Subscriptions',     'Subscriptions & Apple (non-AI)'),
                ('Pets',              'Pet expenses (discontinued)'),
                ('Education',         'Miscellaneous / unclassified'),
                ('Other',             'Miscellaneous / unclassified'),
                ('Travel',            'Travel fund')
            ) AS t(old_name, new_name)
        LOOP
            SELECT id INTO new_id FROM categories WHERE user_id = u.id AND name = m.new_name;
            IF new_id IS NOT NULL THEN
                INSERT INTO category_redirects (user_id, from_name, category_id)
                VALUES (u.id, m.old_name, new_id)
                ON CONFLICT (user_id, from_name) DO UPDATE SET category_id = EXCLUDED.category_id;

                SELECT id INTO old_id FROM categories WHERE user_id = u.id AND name = m.old_name;
                IF old_id IS NOT NULL AND old_id <> new_id THEN
                    UPDATE spend_txns SET category_id = new_id WHERE user_id = u.id AND category_id = old_id;
                    UPDATE category_rules SET category_id = new_id WHERE user_id = u.id AND category_id = old_id;
                    UPDATE category_redirects SET category_id = new_id WHERE user_id = u.id AND category_id = old_id AND from_name <> m.old_name;
                    DELETE FROM categories WHERE id = old_id;
                END IF;
            END IF;
        END LOOP;
    END LOOP;
END $$;
