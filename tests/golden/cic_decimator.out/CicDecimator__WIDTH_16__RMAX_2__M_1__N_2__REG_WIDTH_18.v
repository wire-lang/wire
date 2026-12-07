`timescale 1ns / 1ns
module CicDecimator__WIDTH_16__RMAX_2__M_1__N_2__REG_WIDTH_18 (
    input wire clk,
    input wire rst,
    input wire signed [15:0] input_tdata,
    input wire input_tvalid,
    input wire [1:0] rate,
    input wire output_tready,
    output wire input_tready,
    output wire signed [17:0] output_tdata,
    output wire output_tvalid
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [1:0] cycle;
    initial cycle = 2'd0;
    reg [35:0] sums;
    initial sums = 36'd0;
    reg [35:0] lines;
    initial lines = 36'd0;
    reg [35:0] diffs;
    initial diffs = 36'd0;
    wire [15:0] _t0 = $unsigned(input_tdata);
    wire _t13 = output_tready | (cycle != 2'd0);
    wire [17:0] _t68 = diffs[35:18];
    wire _t16 = input_tvalid & (cycle == 2'd0);
    wire take = input_tvalid & _t13;
    wire more = (cycle < 2'd1) & ((rate == 2'd0) | ({1'b0, cycle} + {1'b0, 2'd1} < {1'b0, rate}));
    wire [17:0] _t37 = sums[17:0];
    wire [17:0] _t40 = sums[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] _t41 = {_t40, _t37 + {{2{_t0[15]}}, _t0}};
    /* verilator lint_on UNUSEDSIGNAL */
    wire give = _t16 & output_tready;
    wire [17:0] _t52 = lines[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] _t53 = {_t52, _t40};
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] _t57 = {_t68, _t40 - lines[17:0]};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [17:0] _t58 = diffs[17:0];
    always @(posedge clk) begin
        if (rst) begin
            cycle <= 2'd0;
            sums <= 36'd0;
            lines <= 36'd0;
            diffs <= 36'd0;
        end else begin
            cycle <= take ? (more ? cycle + 2'd1 : 2'd0) : cycle;
            sums <= take ? {_t40 + _t37, _t41[17:0]} : sums;
            lines <= give ? {_t58, _t53[17:0]} : lines;
            diffs <= give ? {_t58 - _t52, _t57[17:0]} : diffs;
        end
    end
    assign input_tready = _t13;
    assign output_tdata = $signed(_t68);
    assign output_tvalid = _t16;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
