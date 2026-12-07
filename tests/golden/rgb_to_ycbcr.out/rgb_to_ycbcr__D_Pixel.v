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
    wire [15:0] yr_t0 = {8'd0, p[23:16]};
    wire [15:0] yr = {8'd0, 8'h42} * yr_t0;
    wire [15:0] yg_t0 = {8'd0, p[15:8]};
    wire [15:0] yg = {8'd0, 8'h81} * yg_t0;
    wire [15:0] yb_t0 = {8'd0, p[7:0]};
    wire [15:0] yb = {8'd0, 8'h19} * yb_t0;
    wire [15:0] ur = {8'd0, 8'h26} * yr_t0;
    wire [15:0] ug = {8'd0, 8'h4a} * yg_t0;
    wire [15:0] ub_t0 = {8'd0, 8'h70};
    wire [15:0] ub = ub_t0 * yb_t0;
    wire [15:0] vr = ub_t0 * yr_t0;
    wire [15:0] vg = {8'd0, 8'h5e} * yg_t0;
    wire [15:0] vb = {8'd0, 8'h12} * yb_t0;
    wire [16:0] y = {1'b0, yr_s1} + {1'b0, yg_s1} + {1'b0, yb_s1} + 17'h1080;
    wire [16:0] cb = {1'b0, ub_s1} + 17'h8080 - {1'b0, ur_s1} - {1'b0, ug_s1};
    wire [16:0] cr = {1'b0, vr_s1} + 17'h8080 - {1'b0, vg_s1} - {1'b0, vb_s1};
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
    assign out = {{y_s2[15:8], cb_s2[15:8]}, cr_s2[15:8]};
endmodule
