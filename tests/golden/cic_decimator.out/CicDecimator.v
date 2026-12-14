// CicDecimator::<16, 2, 1, 2, 18>  (src/root.wire)
`timescale 1ns / 1ns
module CicDecimator (
    input wire clk,
    input wire rst,
    input wire input_tvalid,
    input wire signed [15:0] input_tdata,
    input wire [1:0] rate,
    input wire output_tready,
    output wire input_tready,
    output wire output_tvalid,
    output wire signed [17:0] output_tdata
);
    reg [1:0] cycle;
    initial cycle = 2'd0;
    reg [35:0] sums;
    initial sums = 36'd0;
    reg [35:0] lines;
    initial lines = 36'd0;
    reg [35:0] diffs;
    initial diffs = 36'd0;
    wire [15:0] input_tdata_u = $unsigned(input_tdata);
    wire [17:0] diffs_1 = diffs[35:18];
    wire take = input_tvalid & input_tready;
    /* verilator lint_off CMPCONST */ // may be constant
    wire more = (cycle < 2'd1) & ((rate == 2'd0) | ({1'b0, cycle} + {1'b0, 2'd1} < {1'b0, rate}));
    /* verilator lint_on CMPCONST */ // may be constant
    wire [17:0] sums_0 = sums[17:0];
    wire [17:0] sums_1 = sums[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] sums_t0 = {sums_1, sums_0 + {{2{input_tdata_u[15]}}, input_tdata_u}};
    /* verilator lint_on UNUSEDSIGNAL */
    wire give = output_tvalid & output_tready;
    wire [17:0] lines_1 = lines[35:18];
    /* verilator lint_off UNUSEDSIGNAL */
    wire [35:0] lines_t0 = {lines_1, sums_1};
    wire [35:0] diffs_t0 = {diffs_1, sums_1 - lines[17:0]};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [17:0] diffs_0 = diffs[17:0];
    always @(posedge clk) begin
        if (rst) begin
            cycle <= 2'd0;
            sums <= 36'd0;
            lines <= 36'd0;
            diffs <= 36'd0;
        end else begin
            cycle <= take ? (more ? cycle + 2'd1 : 2'd0) : cycle;
            sums <= take ? {sums_1 + sums_0, sums_t0[17:0]} : sums;
            lines <= give ? {diffs_0, lines_t0[17:0]} : lines;
            diffs <= give ? {diffs_0 - lines_1, diffs_t0[17:0]} : diffs;
        end
    end
    assign input_tready = output_tready | (cycle != 2'd0);
    assign output_tvalid = input_tvalid & (cycle == 2'd0);
    assign output_tdata = $signed(diffs_1);
endmodule
