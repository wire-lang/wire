`timescale 1ns / 1ns
module rgb_to_ycbcr__D_Pixel (
    input wire pix_clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire pix_rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire [23:0] p,
    output wire [23:0] out
);
    reg [15:0] yr_s1;
    reg [15:0] yg_s1;
    reg [15:0] yb_s1;
    reg [15:0] ub_s1;
    reg [15:0] ur_s1;
    reg [15:0] ug_s1;
    reg [15:0] vr_s1;
    reg [15:0] vg_s1;
    reg [15:0] vb_s1;
    /* verilator lint_off UNUSEDSIGNAL */
    reg [16:0] y_s2;
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    reg [16:0] cb_s2;
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    reg [16:0] cr_s2;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t90 = y_s2[15:8];
    wire [7:0] _t92 = cb_s2[15:8];
    wire [15:0] _t93 = {_t90, _t92};
    wire [7:0] _t95 = cr_s2[15:8];
    wire [23:0] _t96 = {_t93, _t95};
    wire [23:0] _t1 = _t96;
    wire [7:0] _t2 = p[23:16];
    wire [7:0] _t3 = 8'd66;
    wire [15:0] _t4 = {8'd0, _t3};
    wire [15:0] _t5 = {8'd0, _t2};
    wire [15:0] _t6 = _t4 * _t5;
    wire [15:0] yr = _t6;
    wire [7:0] _t8 = p[15:8];
    wire [7:0] _t9 = 8'd129;
    wire [15:0] _t10 = {8'd0, _t9};
    wire [15:0] _t11 = {8'd0, _t8};
    wire [15:0] _t12 = _t10 * _t11;
    wire [15:0] yg = _t12;
    wire [7:0] _t14 = p[7:0];
    wire [7:0] _t15 = 8'd25;
    wire [15:0] _t16 = {8'd0, _t15};
    wire [15:0] _t17 = {8'd0, _t14};
    wire [15:0] _t18 = _t16 * _t17;
    wire [15:0] yb = _t18;
    wire [7:0] _t20 = p[23:16];
    wire [7:0] _t21 = 8'd38;
    wire [15:0] _t22 = {8'd0, _t21};
    wire [15:0] _t23 = {8'd0, _t20};
    wire [15:0] _t24 = _t22 * _t23;
    wire [15:0] ur = _t24;
    wire [7:0] _t26 = p[15:8];
    wire [7:0] _t27 = 8'd74;
    wire [15:0] _t28 = {8'd0, _t27};
    wire [15:0] _t29 = {8'd0, _t26};
    wire [15:0] _t30 = _t28 * _t29;
    wire [15:0] ug = _t30;
    wire [7:0] _t32 = p[7:0];
    wire [7:0] _t33 = 8'd112;
    wire [15:0] _t34 = {8'd0, _t33};
    wire [15:0] _t35 = {8'd0, _t32};
    wire [15:0] _t36 = _t34 * _t35;
    wire [15:0] ub = _t36;
    wire [7:0] _t38 = p[23:16];
    wire [7:0] _t39 = 8'd112;
    wire [15:0] _t40 = {8'd0, _t39};
    wire [15:0] _t41 = {8'd0, _t38};
    wire [15:0] _t42 = _t40 * _t41;
    wire [15:0] vr = _t42;
    wire [7:0] _t44 = p[15:8];
    wire [7:0] _t45 = 8'd94;
    wire [15:0] _t46 = {8'd0, _t45};
    wire [15:0] _t47 = {8'd0, _t44};
    wire [15:0] _t48 = _t46 * _t47;
    wire [15:0] vg = _t48;
    wire [7:0] _t50 = p[7:0];
    wire [7:0] _t51 = 8'd18;
    wire [15:0] _t52 = {8'd0, _t51};
    wire [15:0] _t53 = {8'd0, _t50};
    wire [15:0] _t54 = _t52 * _t53;
    wire [15:0] vb = _t54;
    wire [16:0] _t57 = {1'd0, yr_s1};
    wire [16:0] _t59 = {1'd0, yg_s1};
    wire [16:0] _t60 = _t57 + _t59;
    wire [16:0] _t62 = {1'd0, yb_s1};
    wire [16:0] _t63 = _t60 + _t62;
    wire [16:0] _t64 = 17'd4224;
    wire [16:0] _t65 = _t63 + _t64;
    wire [16:0] y = _t65;
    wire [16:0] _t68 = {1'd0, ub_s1};
    wire [16:0] _t69 = 17'd32896;
    wire [16:0] _t70 = _t68 + _t69;
    wire [16:0] _t72 = {1'd0, ur_s1};
    wire [16:0] _t73 = _t70 - _t72;
    wire [16:0] _t75 = {1'd0, ug_s1};
    wire [16:0] _t76 = _t73 - _t75;
    wire [16:0] cb = _t76;
    wire [16:0] _t79 = {1'd0, vr_s1};
    wire [16:0] _t80 = 17'd32896;
    wire [16:0] _t81 = _t79 + _t80;
    wire [16:0] _t83 = {1'd0, vg_s1};
    wire [16:0] _t84 = _t81 - _t83;
    wire [16:0] _t86 = {1'd0, vb_s1};
    wire [16:0] _t87 = _t84 - _t86;
    wire [16:0] cr = _t87;
    always @(posedge pix_clk) begin
        yr_s1 <= yr;
        yg_s1 <= yg;
        yb_s1 <= yb;
        ub_s1 <= ub;
        ur_s1 <= ur;
        ug_s1 <= ug;
        vr_s1 <= vr;
        vg_s1 <= vg;
        vb_s1 <= vb;
        y_s2 <= y;
        cb_s2 <= cb;
        cr_s2 <= cr;
    end
    assign out = _t1;
endmodule
