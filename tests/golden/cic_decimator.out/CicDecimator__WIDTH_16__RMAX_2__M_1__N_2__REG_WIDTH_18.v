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
    wire [15:0] input_tdata_u = $unsigned(input_tdata);
    wire input_tready_t0 = output_tready | (cycle != 2'd0);
    wire [17:0] output_tdata_t0 = diffs[35:18];
    wire output_tvalid_t0 = input_tvalid & (cycle == 2'd0);
    wire take = input_tvalid & input_tready_t0;
    wire more = (cycle < 2'd1) & ((rate == 2'd0) | ({1'b0, cycle} + {1'b0, 2'd1} < {1'b0, rate}));
    wire [17:0] sums_t0 = sums[17:0];
    wire [17:0] sums_t1 = sums[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] sums_t2 = {sums_t1, sums_t0 + {{2{input_tdata_u[15]}}, input_tdata_u}};
    /* verilator lint_on UNUSEDSIGNAL */
    wire give = output_tvalid_t0 & output_tready;
    wire [17:0] lines_t0 = lines[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] lines_t1 = {lines_t0, sums_t1};
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] diffs_t0 = {output_tdata_t0, sums_t1 - lines[17:0]};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [17:0] lines_t2 = diffs[17:0];
    always @(posedge clk) begin
        if (rst) begin
            cycle <= 2'd0;
            sums <= 36'd0;
            lines <= 36'd0;
            diffs <= 36'd0;
        end else begin
            cycle <= take ? (more ? cycle + 2'd1 : 2'd0) : cycle;
            sums <= take ? {sums_t1 + sums_t0, sums_t2[17:0]} : sums;
            lines <= give ? {lines_t2, lines_t1[17:0]} : lines;
            diffs <= give ? {lines_t2 - lines_t0, diffs_t0[17:0]} : diffs;
        end
    end
    assign input_tready = input_tready_t0;
    assign output_tdata = $signed(output_tdata_t0);
    assign output_tvalid = output_tvalid_t0;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
